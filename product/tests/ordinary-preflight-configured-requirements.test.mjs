// DEFAULT-03 / AI-01: configured operator prerequisites reflect the actual
// selected existing modes, not every optional sibling feature in a section.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";

const root=resolve(import.meta.dirname,"../..");
const binary=process.env.AIP_BIN??join(root,"target/debug/aip");
const base={
 schema:"aip_requirement_provenance",database_adapter:"postgres",
 auth:{issuer:"https://issuer.example",audience:"aip",jwks:{kind:"file",path:"UNUSED_PUBLIC_KEY_SENTINEL"}},
};
// Explicitly synthetic local config, no actual credential or provider use.
const metrics={token_env:"AIP_SYNTHETIC_REQUIREMENTS_METRICS"};
const otlp={endpoint:"https://collector.example"};
const embedding={name:"fixture_embedding",endpoint:"https://models.example/v1/embeddings",model:"fixture-model",api_key_env:"AIP_SYNTHETIC_REQUIREMENTS_EMBED"};
const answer={name:"fixture_answer",endpoint:"https://models.example/v1/chat/completions",model:"fixture-answer-model",api_key_env:"AIP_SYNTHETIC_REQUIREMENTS_ANSWER"};
const corpus={name:"fixture_corpus",embedding_provider:embedding.name,dimensions:8,chunk_chars:100,max_document_bytes:1000,max_document_chunks:10,max_corpus_chunks:100,max_top_k:5,max_context_chars:1000,max_prompt_tokens:2000,max_answer_tokens:100,timeout_ms:30000};
const search={embedding_providers:[embedding],corpora:[corpus]};
const searchInfra=["PostgreSQL JSONB vector store","embedding provider"];
const answerInfra=["PostgreSQL JSONB vector store","embedding and answer provider"];
const obsBoth=["OTLP collector","scrape token"];

const entry=(value,source)=>({value,source});
const slot=(fields)=>({index:0,fields});
// Exact new static-only projection for these fixed fixtures. Keep
// all prior unrelated effective values under the original equality test.
function expectedWorkload(extra){
 const projection={schema:"aip-workload-budgets/1",scope:"static-config-only",readinessChecked:false};
 if(Object.hasOwn(extra,"otlp")){
  projection.otlp={configured:entry(extra.otlp!==null,extra.otlp===null?"explicit-null":"explicit")};
  if(extra.otlp!==null)projection.otlp.fields={
   timeout_ms:Object.hasOwn(extra.otlp,"timeout_ms")?entry(2500,"explicit"):entry(5000,"default")
  };
 }
 if(Object.hasOwn(extra,"rag")){
  projection.rag={configured:entry(extra.rag!==null,extra.rag===null?"explicit-null":"explicit")};
  if(extra.rag!==null){
   projection.rag.corpora=extra.rag.corpora.length?[slot({
    dimensions:entry(8,"explicit"),chunk_chars:entry(100,"explicit"),overlap_chars:entry(0,"default"),
    max_document_bytes:entry(1000,"explicit"),max_document_chunks:entry(10,"explicit"),max_corpus_chunks:entry(100,"explicit"),
    max_owner_chunks:entry(null,"default"),max_top_k:entry(5,"explicit"),max_context_chars:entry(1000,"explicit"),
    max_prompt_tokens:entry(2000,"explicit"),max_answer_tokens:entry(100,"explicit"),timeout_ms:entry(30000,"explicit"),
   })]:[];
   projection.rag.embeddingProviders=[slot({timeout_ms:entry(30000,"default"),max_batch_items:entry(16,"default"),max_in_flight:entry(8,"default")})];
   projection.rag.answerProviders=extra.rag.answer_providers?.length?[slot({timeout_ms:entry(30000,"default"),max_in_flight:entry(8,"default")})]:[];
  }
 }
 return Object.hasOwn(projection,"rag")||Object.hasOwn(projection,"otlp")?projection:undefined;
}

test("offline preflight reports only configured observability and search-only RAG prerequisites",()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-configured-prerequisites-"));
 try{
  const definition=join(dir,"app.aip");
  writeFileSync(definition,"actor principal\nresource Reading { fields { id: Id; label: Text } rows read when true }\n");
  const cases=[
   ["omitted",{},undefined,undefined],
   ["explicit-null",{metrics:null,otlp:null,rag:null},undefined,undefined],
   ["metrics-only",{metrics},["scrape token"],undefined],
   ["metrics-otlp-null",{metrics,otlp:null},["scrape token"],undefined],
   ["otlp-only",{otlp},["OTLP collector"],undefined],
   ["otlp-explicit",{otlp:{...otlp,timeout_ms:2500},metrics:null},["OTLP collector"],undefined],
   ["both",{metrics,otlp},obsBoth,undefined],
   ["search-only",{rag:search},undefined,searchInfra],
   ["search-null-answer",{rag:{...search,corpora:[{...corpus,answer_provider:null}]}},undefined,searchInfra],
   ["search-unused-answer-provider",{rag:{...search,answer_providers:[answer]}},undefined,answerInfra],
   ["answer",{rag:{...search,answer_providers:[answer],corpora:[{...corpus,answer_provider:answer.name}]}},undefined,answerInfra],
   ["empty-corpus-conservative",{rag:{...search,corpora:[]}},undefined,answerInfra],
  ];
  const env={PATH:process.env.PATH??"",HOME:process.env.HOME??dir,AIP_SYNTHETIC_REQUIREMENTS_METRICS:"synthetic-fixture-value-0000000000000000"};
  let reference;
  for(const [name,extra,expectedObs,expectedRag] of cases){
   const config=join(dir,name+".json");
   writeFileSync(config,JSON.stringify({...base,...extra}));
   // Deliberately offline; do not contact collectors, database or model providers.
   const run=spawnSync(binary,["service","preflight",definition,"--config",config],{cwd:root,env,encoding:"utf8",timeout:30000,maxBuffer:4*1024*1024});
   assert.equal(run.error,undefined,run.error?.message);
   assert.equal(run.status,0,run.stdout+run.stderr);
   assert.equal(run.stderr,"");
   const report=JSON.parse(run.stdout);
   assert.equal(report.schema,"aip-preflight/1");
   assert.equal(report.ok,true);
   assert.equal(report.target.configChecked,true);
   assert.deepEqual(report.blocking,[]);
   const effective=report.effectiveConfig;
   assert.equal(effective.scope,"static-config-only");
   assert.equal(effective.defaultsContract.status,"compatible");
   for(const [id,expected] of [["config.observability",expectedObs],["config.rag",expectedRag]]){
    const feature=report.features.find(f=>f.id===id);
    if(expected===undefined){assert.equal(feature,undefined,name+" "+id);continue;}
    assert.equal(feature.configured,true);
    assert.equal(feature.status,"ready");
    assert.equal(feature.activatable,true);
    assert.deepEqual(feature.requires.infrastructure,expected,name+" "+id);
    assert.deepEqual(feature.unmet,[]);
   }
   // Only the explicitly configured redacted workload projection may change.
   // `interpretation` restates which keys each profile wrote (`metrics`, `otlp`, `rag`), so it differs by design.
   assert.equal(effective.interpretation.schema,"aip-config-interpretation/1");
   const {workloadBudgets,interpretation:_interpretation,...unchangedEffective}=effective;
   const expectedBudget=expectedWorkload(extra);
   assert.equal(Object.hasOwn(effective,"workloadBudgets"),expectedBudget!==undefined,name);
   assert.deepEqual(workloadBudgets,expectedBudget,name+" exact workload settings");
   // No sensitive provider/token information.
   for(const forbidden of ["AIP_SYNTHETIC_REQUIREMENTS_METRICS","synthetic-fixture-value","collector.example","models.example","fixture-model","fixture-answer-model","fixture_corpus","AIP_SYNTHETIC_REQUIREMENTS_EMBED","AIP_SYNTHETIC_REQUIREMENTS_ANSWER"]){
    assert.ok(!JSON.stringify(effective).includes(forbidden),forbidden);
   }
   const other=report.features.filter(f=>!["config.observability","config.rag"].includes(f.id));
   if(reference===undefined)reference={effective:unchangedEffective,other};
   else {assert.deepEqual(unchangedEffective,reference.effective,"unchanged effective fields");assert.deepEqual(other,reference.other,"unrelated requirements");}
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});
