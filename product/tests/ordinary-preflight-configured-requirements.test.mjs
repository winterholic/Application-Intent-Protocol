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
   // No new effective settings or sensitive provider/token information.
   for(const forbidden of ["AIP_SYNTHETIC_REQUIREMENTS_METRICS","synthetic-fixture-value","collector.example","models.example","fixture-model","fixture-answer-model","fixture_corpus","AIP_SYNTHETIC_REQUIREMENTS_EMBED","AIP_SYNTHETIC_REQUIREMENTS_ANSWER"]){
    assert.ok(!JSON.stringify(effective).includes(forbidden),forbidden);
   }
   const other=report.features.filter(f=>!["config.observability","config.rag"].includes(f.id));
   if(reference===undefined)reference={effective,other};
   else {assert.deepEqual(effective,reference.effective,"unchanged effective fields");assert.deepEqual(other,reference.other,"unrelated requirements");}
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});
