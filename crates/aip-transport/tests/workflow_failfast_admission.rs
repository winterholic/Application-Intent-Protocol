//! PostgreSQL failFast host admission: an immediate refusal must close the
//! not-yet-started siblings before they acquire a job or a wait deadline.
mod workflow_support;
use aip_transport::{infrastructure::Infrastructure,server::WorkerLang};
use serde_json::{json,Value};
use workflow_support::{Harness,SCHEMA_LOCK};

const SOURCE:&str=r#"
actor principal
operation job reviewCheck {
  input { n: Int }
  output { n: Int }
  allow actor != null and input.n >= 10
  effect none
  deadline 30s
  implementation "wf.strict"
}
operation job reviewFast {
  input { first: Int; later: Int; approver: principal.Id }
  output { approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 1 hours
    failure failFast
    step aFirst { operation reviewCheck; with { n: input.first } }
    step bLater { operation reviewCheck; with { n: input.later } }
    step zWait { wait approve timeout 30s; payload { approved: Bool }; allow actor != null and actor.id = input.approver }
    result { approved: zWait.approved }
  }
}
operation job reviewCollect {
  input { first: Int; later: Int; approver: principal.Id }
  output { approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 1 hours
    failure collect
    step aFirst { operation reviewCheck; with { n: input.first } }
    step bLater { operation reviewCheck; with { n: input.later } }
    step zWait { wait approve timeout 30s; payload { approved: Bool }; allow actor != null and actor.id = input.approver }
    result { approved: zWait.approved }
  }
}
operation job reviewPriorWait {
  input { first: Int; later: Int; approver: principal.Id }
  output { approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 1 hours
    failure failFast
    step gate { wait proceed timeout 30s; payload { proceed: Bool }; allow actor != null and actor.id = input.approver }
    step prior { wait existing timeout 30s; payload { approved: Bool }; allow actor != null and actor.id = input.approver }
    step aFirst { after gate; operation reviewCheck; with { n: input.first } }
    step bLater { after gate; operation reviewCheck; with { n: input.later } }
    step zWait { after gate; wait approve timeout 30s; payload { approved: Bool }; allow actor != null and actor.id = input.approver }
    result { approved: zWait.approved }
  }
}
operation job reviewFanFast {
  input { values: List(Int,4); approver: principal.Id }
  output { approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 1 hours
    failure failFast
    step aFan { each input.values as item max 2; operation reviewCheck; with { n: item } }
    step zWait { wait approve timeout 30s; payload { approved: Bool }; allow actor != null and actor.id = input.approver }
    result { approved: zWait.approved }
  }
}
"#;

type Step=(String,i32,String,Option<String>,bool,bool);
async fn rows(h:&Harness,id:&str)->Vec<Step> {
    h.db.query(&format!("SELECT step,idx,state,error,wait_until IS NOT NULL,job_id IS NOT NULL FROM {}.aip_workflow_steps WHERE run_id=$1::text::uuid ORDER BY step,idx",h.schema),&[&id]).await.unwrap().iter()
      .map(|row|(row.get(0),row.get(1),row.get(2),row.get(3),row.get(4),row.get(5))).collect()
}
fn step(name:&str,index:i32,state:&str,error:Option<&str>,opened:bool)->Step {
    (name.into(),index,state.into(),error.map(str::to_owned),opened,false)
}
fn denied(name:&str,index:i32)->Step { step(name,index,"FAILED",Some("WIRE.ACCESS_DENIED"),false) }
fn skipped(name:&str,index:i32)->Step { step(name,index,"SKIPPED",None,false) }
fn cancelled(name:&str)->Step { step(name,0,"CANCELLED",None,true) }
fn success(name:&str)->Step { step(name,0,"SUCCEEDED",None,true) }

async fn failed(h:&Harness,server:&aip_transport::server::Server,id:&str)->Value {
    let status=h.settled(server,id,10).await;
    assert_eq!(status["run"]["state"],"FAILED","{status}");
    assert_eq!(status["run"]["error"],"WIRE.ACCESS_DENIED","{status}");
    assert!(h.children(id).await.is_empty(),"no refused or skipped child may receive a job");
    status
}

#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn native_failfast_refusal_stops_unadmitted_steps_but_collect_and_prior_waits_keep_semantics() {
    let _lock=SCHEMA_LOCK.lock().await;
    let h=Harness::new_with_source(SOURCE).await;
    // Same ordinary listener and module validation as the existing workflow
    // suite. Every child input lies outside its own declared allow, so no
    // worker executable needs to start, and zero child jobs proves this.
    let server=h.start(WorkerLang::Node,aip_test_support::test_database_url!().to_owned(),Infrastructure::default()).await;
    let input=json!({"first":1,"later":2,"approver":2});
    let mut false_admissions=vec![];

    let collect=h.enqueue(&server,"reviewCollect",input.clone(),"collect-refusal").await;
    h.wait_for_step(&collect,"zWait","WAITING",10).await;
    assert_eq!(rows(&h,&collect).await,vec![denied("aFirst",0),denied("bLater",0),step("zWait",0,"WAITING",None,true)]);
    let accepted=h.signal(&server,"approver",&collect,"approve","collect-signal",json!({"approved":true})).await;
    assert_eq!(accepted["ok"],true,"{accepted}");
    let _=failed(&h,&server,&collect).await;
    assert_eq!(rows(&h,&collect).await,vec![denied("aFirst",0),denied("bLater",0),success("zWait")]);

    let fast=h.enqueue(&server,"reviewFast",input.clone(),"fast-refusal").await;
    let _=failed(&h,&server,&fast).await;
    let got=rows(&h,&fast).await;
    let want=vec![denied("aFirst",0),skipped("bLater",0),skipped("zWait",0)];
    if got!=want {
        assert_eq!(got,vec![denied("aFirst",0),denied("bLater",0),cancelled("zWait")],"unexpected baseline behavior");
        false_admissions.push("independent siblings and wait");
    }
    assert_eq!(h.enqueue(&server,"reviewFast",input.clone(),"fast-refusal").await,fast,"same-key replay");
    assert_eq!(rows(&h,&fast).await,got);

    // A wait already admitted on an earlier pass is cancelled, not rewritten as
    // skipped. Only the newly ready, still-pending siblings must stay unopened.
    let prior=h.enqueue(&server,"reviewPriorWait",input.clone(),"prior-wait-refusal").await;
    h.wait_for_step(&prior,"gate","WAITING",10).await;
    h.wait_for_step(&prior,"prior","WAITING",10).await;
    let accepted=h.signal(&server,"approver",&prior,"proceed","gate-signal",json!({"proceed":true})).await;
    assert_eq!(accepted["ok"],true,"{accepted}");
    let _=failed(&h,&server,&prior).await;
    let got=rows(&h,&prior).await;
    let want=vec![denied("aFirst",0),skipped("bLater",0),success("gate"),cancelled("prior"),skipped("zWait",0)];
    if got!=want {
        assert_eq!(got,vec![denied("aFirst",0),denied("bLater",0),success("gate"),cancelled("prior"),cancelled("zWait")]);
        false_admissions.push("siblings after earlier admitted waits");
    }

    let fan=h.enqueue(&server,"reviewFanFast",json!({"values":[1,2],"approver":2}),"fan-refusal").await;
    let _=failed(&h,&server,&fan).await;
    let got=rows(&h,&fan).await;
    // Expansion is persisted before admission; the remaining pending item
    // and the independent wait must stay unopened after idx0 is refused.
    let want=vec![denied("aFan",0),skipped("aFan",1),skipped("zWait",0)];
    if got!=want {
        assert_eq!(got,vec![denied("aFan",0),denied("aFan",1),cancelled("zWait")]);
        false_admissions.push("remaining fan-out item");
    }

    server.shutdown().await.unwrap();
    assert!(false_admissions.is_empty(),"failFast admitted further synchronous work after its first refusal: {false_admissions:?}");
}
