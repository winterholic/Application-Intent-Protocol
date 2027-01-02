//! Direct actual PostgreSQL managed Host + settled job tests. No Worker
//! process is launched and no external provider is contacted.
use super::*;
use aip_execution::integrations::{Broker,EndpointConfig,StatusRetryPolicy};
use spike_v4_worker::JobHost as _;
use std::{net::SocketAddr,sync::{Arc,Mutex}};
use tokio::{io::{AsyncReadExt,AsyncWriteExt},net::{TcpListener,TcpStream}};

const DB:&str=aip_test_support::test_database_url!();
const SOURCE:&str=r#"
resource Member { fields { id: Id } }
actor Member
operation job work {
 input { value: Text }
 output { done: Bool }
 allow true
 effect managed
 access http.selected, http.ordinary, http.notSelected, http.lost, http.truncated
 deadline 5s
 implementation "fixture.noop"
}
"#;

#[derive(Clone,Debug)]
struct Request { path:String,key:String,body:Vec<u8> }
async fn read_request(socket:&mut TcpStream)->Request {
    let mut bytes=Vec::new();let mut chunk=[0u8;4096];
    let end=loop {
        let n=socket.read(&mut chunk).await.unwrap();assert!(n>0);
        bytes.extend_from_slice(&chunk[..n]);assert!(bytes.len()<16384);
        if let Some(i)=bytes.windows(4).position(|w|w==b"\r\n\r\n") {break i+4;}
    };
    let header=std::str::from_utf8(&bytes[..end]).unwrap();
    let path=header.lines().next().unwrap().split_ascii_whitespace().nth(1).unwrap().to_owned();
    let fields=header.lines().skip(1).filter_map(|line|line.split_once(':')).map(|(k,v)|(k.to_ascii_lowercase(),v.trim().to_owned())).collect::<std::collections::HashMap<_,_>>();
    let key=fields.get("idempotency-key").unwrap().clone();
    let len=fields.get("content-length").unwrap().parse::<usize>().unwrap();
    assert!(len<=1024);
    while bytes.len()<end+len {
        let n=socket.read(&mut chunk).await.unwrap();assert!(n>0);bytes.extend_from_slice(&chunk[..n]);
    }
    Request{path,key,body:bytes[end..end+len].to_vec()}
}

async fn provider()->(SocketAddr,Arc<Mutex<Vec<Request>>>,tokio::task::JoinHandle<()>) {
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr=listener.local_addr().unwrap();
    let records=Arc::new(Mutex::new(Vec::<Request>::new()));
    let seen=records.clone();
    let task=tokio::spawn(async move {
        loop {
            let (mut socket,_)=listener.accept().await.unwrap();
            let request=tokio::time::timeout(Duration::from_secs(2),read_request(&mut socket)).await.unwrap();
            let count={let mut rows=seen.lock().unwrap();let n=rows.iter().filter(|r|r.path==request.path).count();rows.push(request.clone());n};
            let (status,headers,body)=match (request.path.as_str(),count) {
                ("/selected",0)=>("429 Too Many Requests","Retry-After: 2\r\n",r#"{"busy":true}"#),
                ("/selected",1)=>("503 Service Unavailable","Retry-After: 5\r\nRetry-After: 6\r\n",r#"{"busy":true}"#),
                ("/selected",2)=>("200 OK","",r#"{"done":true}"#),
                ("/ordinary",0)=>("503 Service Unavailable","Retry-After: 2\r\n",r#"{"ordinary":true}"#),
                ("/notSelected",0)=>("400 Bad Request","",r#"{"bad":true}"#),
                ("/lost",0)=>{drop(socket);continue;}
                ("/truncated",0)=>{
                    socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: 100\r\nRetry-After: 2\r\nConnection: close\r\n\r\n{").await.unwrap();
                    drop(socket);continue;
                }
                other=>panic!("unexpected provider request or duplicate: {other:?}"),
            };
            let response=format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (addr,records,task)
}
fn endpoint(addr:SocketAddr,name:&str)->EndpointConfig {
    EndpointConfig{name:name.into(),url:format!("http://{addr}/{name}"),method:"POST".into(),timeout:Duration::from_millis(900),
      max_request_bytes:1024,max_response_bytes:1024,secret_header:None,resolved:vec![addr],allow_loopback:true,allow_private_networks:false,circuit_breaker:None,oauth:None,query:None}
}

struct Owned {schema:String,oid:u32,workers:std::path::PathBuf,workers_owned:bool,cleaned:bool}
impl Owned {
    fn cleanup_sql(&self)->String {
        let s=&self.schema;let oid=self.oid;
        format!("DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{s}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {s} CASCADE'; END IF; END $$")
    }
    async fn cleanup(&mut self,db:&tokio_postgres::Client) {
        db.batch_execute(&self.cleanup_sql()).await.unwrap();
        assert!(db.query_one("SELECT to_regnamespace($1) IS NULL",&[&self.schema]).await.unwrap().get::<_,bool>(0));
        if self.workers_owned { std::fs::remove_dir_all(&self.workers).unwrap();self.workers_owned=false; } self.cleaned=true;
    }
}
impl Drop for Owned {fn drop(&mut self){
    if self.cleaned{return}
    let sql=self.cleanup_sql();
    if !std::process::Command::new("psql").args(["-X","-q","-v","ON_ERROR_STOP=1","-d",DB,"-c",&sql]).output().is_ok_and(|r|r.status.success()) {eprintln!("status retry owned fixture cleanup failed");}
    if self.workers_owned { let _=std::fs::remove_dir_all(&self.workers); }
}}
struct TestAuth(String);
impl crate::auth::Authenticator for TestAuth {
    fn verify_session<'a>(&'a self,_:&'a str)->std::pin::Pin<Box<dyn std::future::Future<Output=std::result::Result<crate::auth::Session,crate::auth::AuthError>>+Send+'a>> {
        Box::pin(async{Err(crate::auth::AuthError::BadSignature)})
    }
    fn verify_durable_in<'a>(&'a self,grant:&'a DurablePrincipal,tx:&'a tokio_postgres::Transaction<'_>)->std::pin::Pin<Box<dyn std::future::Future<Output=std::result::Result<(),crate::auth::AuthError>>+Send+'a>> {
        Box::pin(async move {
            let row=tx.query_opt(&format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3 FOR SHARE",self.0),&[&grant.issuer,&grant.subject,&grant.actor_id]).await.map_err(|_|crate::auth::AuthError::Unavailable)?;
            if row.is_some_and(|row|row.get::<_,bool>(0)&&row.get::<_,i64>(1)==grant.min_iat&&grant.issued_at>=grant.min_iat) {Ok(())}else{Err(crate::auth::AuthError::BadSignature)}
        })
    }
}

fn host(rt:&Arc<Runtime>,facts:&Arc<Value>,wire:IdWire,lease:Lease,grant:&DurablePrincipal)->Host {
    Host{rt:rt.clone(),facts:facts.clone(),wire,lease,grant:grant.clone(),prefix:String::new(),depth:0,
      budget:Arc::new(std::sync::atomic::AtomicUsize::new(0)),capabilities:facts["operations"]["work"]["access"].as_object().unwrap().keys().cloned().collect(),
      nested_authorizations:Vec::new(),effect_span_id:String::new(),refusal:Default::default(),provider_retry:None}
}
async fn enqueue(db:&mut tokio_postgres::Client,rt:&Arc<Runtime>,facts:&Arc<Value>,wire:IdWire,grant:&DurablePrincipal,key:&str)->aip_execution::Run {
    let tx=db.transaction().await.unwrap();
    guard(&tx,rt,grant).await.unwrap();
    let run=submit(&tx,rt,facts,wire,grant,"work",&json!({"value":"fixture"}),key,0,false).await.unwrap();
    tx.commit().await.unwrap();run
}
async fn effect(db:&tokio_postgres::Client,schema:&str,lease:&Lease)->(String,String,Option<Value>) {
    let row=db.query_one(&format!("SELECT state,request_digest,result FROM {schema}.aip_effects WHERE run_id=$1"),&[&lease.run_id]).await.unwrap();
    (row.get(0),row.get(1),row.get(2))
}
async fn settle(rt:&Arc<Runtime>,facts:&Arc<Value>,wire:IdWire,store:&Store,lease:&Lease,grant:&DurablePrincipal,result:Result<Value>,hint:Option<i64>,expected:&str) {
    let mut attempted=None;
    let value=settle_attempt(rt,facts,wire,store,lease,Some(grant),&result,hint,None,None,&mut attempted).await;
    assert!(matches!(value,Settlement::Decided{state,..} if state==expected),"settlement must acknowledge {expected}");
}
async fn clock_ms(db:&tokio_postgres::Client)->i64 {db.query_one("SELECT (extract(epoch FROM clock_timestamp())*1000)::bigint",&[]).await.unwrap().get(0)}
async fn timing(db:&tokio_postgres::Client,schema:&str,lease:&Lease)->(i64,i64) {
    let r=db.query_one(&format!("SELECT (extract(epoch FROM next_run_at)*1000)::bigint,(extract(epoch FROM run_deadline)*1000)::bigint FROM {schema}.aip_jobs WHERE id=$1"),&[&lease.run_id]).await.unwrap();(r.get(0),r.get(1))
}
async fn due(db:&tokio_postgres::Client,schema:&str,lease:&Lease) {
    db.execute(&format!("UPDATE {schema}.aip_jobs SET next_run_at=clock_timestamp()-interval '1 millisecond' WHERE id=$1 AND state='QUEUED'"),&[&lease.run_id]).await.unwrap();
}

/// The SQL renderer has a process-global schema. Run this exact isolated
/// native test explicitly with --ignored; no other test may share its schema.
#[tokio::test(flavor="multi_thread",worker_threads=4)]
#[ignore = "owned PostgreSQL direct Host process-global schema; run explicitly in isolated test binary"]
async fn answered_status_retry_uses_one_provider_key_and_never_resends_unknown_effect() {
    assert_eq!(aip_test_support::database_url(),DB);
    let schema=format!("aip_status_retry_{}",uuid::Uuid::new_v4().simple());
    spike_v2_read::sqlgen::try_set_schema(&schema).unwrap();
    let mut db=spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    assert!(db.query_one("SELECT to_regnamespace($1) IS NULL",&[&schema]).await.unwrap().get::<_,bool>(0));
    let facts=Arc::new(spike_v1_fixture::load_str(SOURCE,spike_v1_fixture::Form::A).unwrap_or_else(|e|panic!("{e:?}")).execution);
    aip_migrate::init_with_wire(DB,&schema,&facts,"decimal").await.unwrap();
    let oid=db.query_one("SELECT oid FROM pg_namespace WHERE nspname=$1 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)",&[&schema]).await.unwrap().get(0);
    let workers=std::env::temp_dir().join(format!("aip-status-retry-{}",uuid::Uuid::new_v4().simple()));
    let mut owned=Owned{schema:schema.clone(),oid,workers,workers_owned:false,cleaned:false};
    #[cfg(unix)] {use std::os::unix::fs::DirBuilderExt;let mut builder=std::fs::DirBuilder::new();builder.mode(0o700);builder.create(&owned.workers).unwrap();}
    #[cfg(not(unix))] std::fs::create_dir(&owned.workers).unwrap();
    owned.workers_owned=true;
    std::fs::write(owned.workers.join("fixture.mjs"),"export async function noop() { throw new Error('no worker invoked'); }\n").unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('fixture','member',1)")).await.unwrap();
    let grant=DurablePrincipal{issuer:"fixture".into(),subject:"member".into(),actor_id:1,issued_at:1,min_iat:0};
    let (addr,records,server)=provider().await;
    let policy=StatusRetryPolicy::new(vec![429,503],true).unwrap();
    let names=["selected","ordinary","notSelected","lost","truncated"];
    let broker=Arc::new(Broker::new(names.iter().map(|name|endpoint(addr,name)).collect()).unwrap().with_status_retries(names.iter().filter(|name|**name!="ordinary").map(|name|(name.to_string(),policy.clone())).collect()).unwrap());
    let mut infrastructure=crate::infrastructure::Infrastructure::default();
    infrastructure.job_backoffs.insert("work".into(),aip_execution::job_backoff::BackoffPolicy::new(200,500,2,aip_execution::job_backoff::Jitter::None).unwrap());
    let rt=Arc::new(Runtime{infrastructure,db_pool:Some(Arc::new(crate::pool::ConnectionPool::new(DB,crate::pool::PoolOptions::default()).unwrap())),admission:None,
      realtime_slots:tokio::sync::Semaphore::new(2),realtime_preauth:tokio::sync::Semaphore::new(2),object_slots:tokio::sync::Semaphore::new(2),db_url:DB.into(),
      broker:Some(broker),enable_file_uploads:false,fault_injection:false,extensions:Some(crate::server::ReadExtensions{lang:spike_v4_worker::Lang::Node,dir:owned.workers.clone()}),
      write_extensions:false,extension_slots:tokio::sync::Semaphore::new(2),principal_slots:crate::slots::PrincipalSlotSet::unlimited(),options:crate::server::ServerOptions::default(),
      authenticator:Some(Arc::new(TestAuth(schema.clone()))),deployment:Some(crate::server::DeploymentFence::new(schema.clone(),spike_v1_fixture::digest(&facts)).unwrap()),otlp:None});
    let wire=IdWire::DecimalString;let store=Store::new(&schema).unwrap();
    let input=json!({"key":"stable","input":{"value":"same"}});
    let run=enqueue(&mut db,&rt,&facts,wire,&grant,"selected").await;
    let mut original_digest=None;
    for (attempt,status,hint,wait) in [(1,429,Some(2000),2000),(2,503,None,400)] {
        let lease=store.claim(&*db,"fixture-worker").await.unwrap().unwrap();
        assert_eq!(lease.run_id.to_string(),run.id);assert_eq!(lease.attempt,attempt);
        let mut h=host(&rt,&facts,wire,lease.clone(),&grant);
        let error=h.call("http","selected",&input).await.unwrap_err();
        assert_eq!(error.code,"WIRE.RETRY_LATER");assert_eq!(spike_v4_worker::provider_retry_hint(&error),Some(hint));
        let (state,digest,marker)=effect(&db,&schema,&lease).await;
        assert_eq!(state,"FAILED");assert_eq!(marker.unwrap(),json!({"code":"WIRE.RETRY_LATER","retryableHttp":true,"answeredStatus":status,"afterMs":hint}));
        if let Some(old)=&original_digest { assert_eq!(old,&digest); } else { original_digest=Some(digest); }
        let original=timing(&db,&schema,&lease).await.1;
        let before=clock_ms(&db).await;
        settle(&rt,&facts,wire,&store,&lease,&grant,Err(error.code),spike_v4_worker::retry_after_ms(&error),"QUEUED").await;
        let after=clock_ms(&db).await;let (next,deadline)=timing(&db,&schema,&lease).await;
        assert!((before+wait-1..=after+wait+1).contains(&next),"chosen wait: {next} vs {before}..{after} + {wait}");
        assert_eq!(deadline-original,if attempt==1 {1800}else{0});
        due(&db,&schema,&lease).await;
    }
    let last=store.claim(&*db,"fixture-worker").await.unwrap().unwrap();assert_eq!(last.attempt,3);
    let mut h=host(&rt,&facts,wire,last.clone(),&grant);
    let response=h.call("http","selected",&input).await.unwrap();assert_eq!(response["status"],200);
    assert_eq!(effect(&db,&schema,&last).await.1,original_digest.unwrap());
    assert_eq!(h.call("http","selected",&input).await.unwrap(),response);
    settle(&rt,&facts,wire,&store,&last,&grant,Ok(json!({"done":true})),None,"SUCCEEDED").await;
    drop(h);
    for (name,status) in [("ordinary",503),("notSelected",400)] {
        let run=enqueue(&mut db,&rt,&facts,wire,&grant,name).await;
        let lease=store.claim(&*db,"fixture-worker").await.unwrap().unwrap();assert_eq!(lease.run_id.to_string(),run.id);
        let mut h=host(&rt,&facts,wire,lease.clone(),&grant);
        let response=h.call("http",name,&input).await.unwrap();assert_eq!(response["status"],status);
        assert_eq!(effect(&db,&schema,&lease).await.0,"SUCCEEDED");assert_eq!(h.call("http",name,&input).await.unwrap(),response);
        settle(&rt,&facts,wire,&store,&lease,&grant,Ok(json!({"done":true})),None,"SUCCEEDED").await;
    }
    for name in ["lost","truncated"] {
        let run=enqueue(&mut db,&rt,&facts,wire,&grant,name).await;
        let lease=store.claim(&*db,"fixture-worker").await.unwrap().unwrap();assert_eq!(lease.run_id.to_string(),run.id);
        let mut h=host(&rt,&facts,wire,lease.clone(),&grant);
        assert_eq!(h.call("http",name,&input).await.unwrap_err().code,"WIRE.EFFECT_UNKNOWN");
        let row=effect(&db,&schema,&lease).await;assert_eq!(row.0,"UNKNOWN");assert_eq!(row.2,None);
        // An exact replay of an uncertain effect is refused before sending.
        assert_eq!(h.call("http",name,&input).await.unwrap_err().code,"WIRE.EFFECT_UNKNOWN");assert_eq!(effect(&db,&schema,&lease).await,row);
        settle(&rt,&facts,wire,&store,&lease,&grant,Err("WIRE.EFFECT_UNKNOWN"),None,"FAILED").await;
        assert!(store.claim(&*db,"fixture-worker").await.unwrap().is_none());
    }
    let records=records.lock().unwrap().clone();
    assert_eq!(records.len(),7);
    let selected:Vec<_>=records.iter().filter(|r|r.path=="/selected").collect();assert_eq!(selected.len(),3);
    assert!(selected.iter().all(|r|r.key==selected[0].key&&r.body==selected[0].body));
    assert!(!selected[0].key.is_empty());
    for name in ["ordinary","notSelected","lost","truncated"] {assert_eq!(records.iter().filter(|r|r.path==format!("/{name}")).count(),1);}
    eprintln!("actual selected retries 429/503->200, identical provider key+body; ordinary/unselected once; lost/truncated unknown once, seven requests");
    server.abort();let _=server.await;
    // Host/runtime references have ended; no background worker runs.
    drop(rt);
    owned.cleanup(&db).await;
}

#[test]
fn provider_child_retry_marker_is_only_exact_managed_job_receipt() {
    let managed=json!({"kind":"job","effect":"managed"});
    let pure=json!({"kind":"job","effect":"none","access":{}});
    let marker=json!({"code":"WIRE.RETRY_LATER","retryableProviderChild":true});
    assert!(retryable_provider_child_journal_result(&managed,&marker));
    assert!(!retryable_nested_journal_result(&managed,&marker));
    assert!(!retryable_provider_child_journal_result(&pure,&marker));
    assert!(!retryable_provider_child_journal_result(&managed,&json!({"code":"WIRE.RETRY_LATER","retryableProviderChild":true,"extra":true})));
    assert!(!retryable_nested_journal_result(&managed,&json!({"code":"WIRE.RETRY_LATER"})));
    assert!(nested_retry_marker(&managed,"WIRE.RETRY_LATER",false,false).is_none(),"ordinary child retryLater remains catchable");
}
