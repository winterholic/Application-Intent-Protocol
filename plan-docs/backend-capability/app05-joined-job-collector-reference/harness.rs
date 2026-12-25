use aip_execution::{self as jobs,Store,NewRun,Error as StoreError};
use serde_json::{json,Value};
use tokio_postgres::{Client,NoTls};
use std::process::Command;
const SCHEMA:&str="aip_app05_jobs";
const OWNER:&str="fixture-collector-owner";
const PERIOD:&str="2030-01-01";
fn ck(n:&str,p:bool){assert!(p,"{n}");println!("PASS {n}");}
async fn db()->Client{
 let dsn=std::env::var("APP05_DB").unwrap();assert!(dsn.contains("127.0.0.1:55491/aip_test_app05_join"));
 let (c,conn)=tokio_postgres::connect(&dsn,NoTls).await.unwrap();tokio::spawn(async move{conn.await.unwrap();});
 let r=c.query_one("SELECT current_database(),inet_server_port()", &[]).await.unwrap();assert_eq!(r.get::<_,String>(0),"aip_test_app05_join");assert_eq!(r.get::<_,i32>(1),55491);c
}
fn new()->NewRun{NewRun{owner:OWNER.into(),actor:1,grant:json!({"fixture_only":true}),operation:"collectPartition".into(),contract:"fixture-contract".into(),deployment:"fixture-deployment".into(),implementation:"trusted-external-collector".into(),input:json!({"source":"synthetic","series":"fixture","period":PERIOD}),key:format!("schedule:synthetic:fixture:{PERIOD}"),timeout_ms:4000,max_attempts:3,ttl_ms:60_000,delay_ms:0,trace_id:None}}
async fn obs(c:&Client,id:&str,phase:&str){
 let r=c.query_one(&format!("SELECT jsonb_build_object('id',id,'state',state,'attempt',attempt,'epoch',lease_epoch,'lease_owner',lease_owner,'lease_until',lease_until,'attempt_deadline',attempt_deadline,'run_deadline',run_deadline,'next_run_at',next_run_at,'error',error,'output',output,'key',idempotency_key) FROM {SCHEMA}.aip_jobs WHERE id::text=$1"),&[&id]).await.unwrap();let v:Value=r.get(0);
 println!("OBS {}",json!({"phase":phase,"pid":std::process::id(),"row":v}));
}
fn collect(mode:&str,period:&str)->std::process::Output{Command::new("python3").args(["-B","collector.py",mode,period]).output().unwrap()}
#[tokio::main]
async fn main(){
 let mode=std::env::args().nth(1).expect("phase");let a=db().await;let s=Store::new(SCHEMA).unwrap();
 if mode=="init"{
  a.batch_execute(&format!("CREATE SCHEMA {SCHEMA}; {}",jobs::ddl(SCHEMA).unwrap())).await.unwrap();let b=db().await;let t=Store::new(SCHEMA).unwrap();
  let (x,y)=tokio::join!(s.enqueue(&a,new()),t.enqueue(&b,new()));let(x,y)=(x.unwrap(),y.unwrap());
  ck("concurrent exact schedule key one native job",x.id==y.id&&x.state=="QUEUED");
  let mut changed=new();changed.input=json!({"source":"synthetic","series":"fixture","period":"2030-01-02"});
  ck("changed input same schedule key refused",matches!(s.enqueue(&a,changed).await,Err(StoreError::IdempotencyConflict)));
  std::fs::write("job-id.txt",&x.id).unwrap();obs(&a,&x.id,"enqueued").await;return
 }
 let id=std::fs::read_to_string("job-id.txt").unwrap();let worker=format!("worker-{mode}");let attempt=match mode.as_str(){"first"=>1,"lost"=>2,"recover"=>3,_=>panic!("bad mode")};
 let l=s.claim(&a,&worker).await.unwrap().expect("claim");ck("exact scheduled ID and expected attempt/epoch",l.run_id.to_string()==id&&l.attempt==attempt&&l.epoch==attempt as i64&&l.input["period"]==PERIOD&&l.input["source"]=="synthetic"&&l.input["series"]=="fixture");
 obs(&a,&id,&format!("claimed-{mode}")).await;
 if mode=="recover"{
  let old:Value=serde_json::from_str(&std::fs::read_to_string("lost-lease.json").unwrap()).unwrap();let mut stale=l.clone();stale.epoch=old["epoch"].as_i64().unwrap();stale.attempt=old["attempt"].as_i64().unwrap() as i32;stale.worker=old["worker"].as_str().unwrap().into();
  ck("saved stale lease exact same run id",old["id"]==id);
  ck("old epoch invalid after actual reclaim",!s.check_lease(&a,&stale).await.unwrap());
  ck("old epoch cannot settle",!s.finish(&a,&stale,json!({"incorrect":true})).await.unwrap());
 }
 let out=collect(&mode,l.input["period"].as_str().unwrap());println!("COLLECTOR_EXIT {:?} stdout_len={} stderr_len={}",out.status.code(),out.stdout.len(),out.stderr.len());
 std::fs::write(format!("collector-{mode}.stdout"),&out.stdout).unwrap();std::fs::write(format!("collector-{mode}.stderr"),&out.stderr).unwrap();
 if mode=="first"{
  ck("actual external collection process failed before effect",out.status.code()==Some(75));
  ck("actual Store retry_after_state queued",s.retry_after_state(&a,&l,"fixture_provider_before_effect",Some(1000)).await.unwrap()==Some("QUEUED"));
  ck("backoff immediate claim none",s.claim(&a,"worker-too-early").await.unwrap().is_none());
  obs(&a,&id,"retry-queued").await;
 }else if mode=="lost"{
  ck("actual external process exited after native commit without app result",out.status.code()==Some(76)&&out.stdout.is_empty());
  ck("lease still valid at lost-app-ack cut",s.check_lease(&a,&l).await.unwrap());
  std::fs::write("lost-lease.json",serde_json::to_string(&json!({"id":id,"epoch":l.epoch,"attempt":l.attempt,"worker":l.worker})).unwrap()).unwrap();
  obs(&a,&id,"lost-before-finish").await;
  // Deliberately end this process WITHOUT finish/retry/ack. Real native lease expiry will allow next process claim.
 }else{
  ck("fresh external process recovery returned stable output",out.status.success());
  let result:Value=serde_json::from_slice(&out.stdout).unwrap();
  ck("stable collector result exact row count/sum",result==json!({"period":PERIOD,"rowCount":3,"sum":102}));
  ck("actual Store finish succeeds after receipt recovery",s.finish(&a,&l,result.clone()).await.unwrap());
  ck("duplicate Store finish refused",!s.finish(&a,&l,result.clone()).await.unwrap());
  ck("actual Store result owner exact",s.result(&a,&id,OWNER).await.unwrap().unwrap().output==result);
  ck("foreign owner result refused",s.result(&a,&id,"other").await.unwrap().is_none());
  let r=s.enqueue(&a,new()).await.unwrap();ck("same schedule key terminal replay same id",r.id==id&&r.state=="SUCCEEDED");
  ck("terminal job not claimable",s.claim(&a,"worker-extra").await.unwrap().is_none());
  obs(&a,&id,"settled").await;
 }
}
