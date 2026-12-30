// Portable supplemental source-only AST comparison; use the already pinned
// TypeScript 7 package via explicit path. No worker import or execution.
import fs from "node:fs"; import path from "node:path"; import {pathToFileURL} from "node:url";
const [packageRoot, projectFile, ...files] = process.argv.slice(2);
if (!packageRoot || !projectFile || !files.length) throw new Error("usage: audit-js.mjs <typescript-root> <tsconfig> <files...>");
const {API} = await import(pathToFileURL(path.join(packageRoot,"dist/api/sync/api.js")));
const {SyntaxKind:K} = await import(pathToFileURL(path.join(packageRoot,"dist/ast/index.js")));
const api = new API({cwd:path.dirname(projectFile)});
function name(n) {if(!n)return ""; if(n.kind===K.Identifier)return n.text; if(n.kind===K.PropertyAccessExpression)return name(n.expression)+"."+name(n.name); return "";}
function lit(n) {return n?.kind===K.StringLiteral?n.text:null;}
function dict(n) {if(n?.kind!==K.ObjectLiteralExpression)return null;
 const m=new Map();
 for(const p of n.properties){if(p.kind!==K.PropertyAssignment)return null;const k=name(p.name)||lit(p.name);if(!k||m.has(k))return null;m.set(k,p.initializer)}return m;}
function literals(n){if(n?.kind!==K.ArrayLiteralExpression)return null;const a=n.elements.map(lit);return a.every(x=>typeof x==="string")&&new Set(a).size===a.length?a:null;}
const nestedKinds=new Set([K.FunctionDeclaration,K.FunctionExpression,K.ArrowFunction,K.ClassDeclaration,K.ClassExpression,K.MethodDeclaration]);
function walk(n,cb){if(nestedKinds.has(n.kind))return;cb(n);n.forEachChild(c=>{walk(c,cb);return undefined;});}
const rows=[], applied=[], excluded=[];
try{
 const snapshot=api.updateSnapshot({openProjects:[projectFile]}); const project=snapshot.getProject(projectFile); if(!project)throw Error("project unavailable");
 for(const file of files){
   const source=project.program.getSourceFile(file); if(!source)throw Error("source unavailable: "+file);
   const syntax=project.program.getSyntacticDiagnostics(file); if(syntax.length)throw Error("syntax diagnostics in "+file);
   const text=fs.readFileSync(file,"utf8");
   for(const fn of source.statements){
      if(fn.kind!==K.FunctionDeclaration||!fn.body||!fn.name)continue;
      let calls=[];walk(fn.body,n=>{ if(n.kind===K.CallExpression)calls.push(n);});
      const operations=[...new Set(calls.map(c=>name(c.expression)).filter(n=>n.startsWith("ctx.")))].sort();
      const effects=operations.filter(n=>!["ctx.data.read","ctx.reject"].includes(n)); 
      if(effects.length)excluded.push({file:path.basename(file),function:name(fn.name),effects});
      for(const c of calls){
         const op=name(c.expression), line=text.slice(0,c.pos).split("\n").length;
         if(op==="ctx.data.read"){
            const m=dict(c.arguments[0]);if(!m)continue;const read=lit(m.get("read")),fields=literals(m.get("select"));if(!read||!fields?.length)continue;
            const filter=m.get("filter"); const filterShape=filter?.kind===K.ArrayLiteralExpression?filter.elements.map(x=>{const d=dict(x);return d?{field:lit(d.get("field")),op:lit(d.get("op"))}:null}):null;
            rows.push({file:path.basename(file),function:name(fn.name),line,read,fields,filterShape,mixedEffects:effects.length>0,kind:"candidate-structural-only",replacementEligible:false});
         } else if(op==="ctx.data.apply"){
            const resource=lit(c.arguments[0]),transition=lit(c.arguments[1]); if(resource&&transition)applied.push({file:path.basename(file),function:name(fn.name),line,resource,transition,kind:"existing-declared-transition-use",replacementEligible:false});
         }
      }
   }
 }
 function groups(items,key){
   const m=new Map();for(const row of items){const k=key(row);if(!m.has(k))m.set(k,[]);m.get(k).push(row)}
   return [...m.values()].filter(x=>x.length>=2&&new Set(x.map(y=>y.file)).size>=2);
 }
 console.log(JSON.stringify({readCalls:rows,transitionCalls:applied,structuralReadGroups:groups(rows,x=>JSON.stringify([x.read,x.fields])),existingTransitionReuseGroups:groups(applied,x=>JSON.stringify([x.resource,x.transition])),mixedEffectFunctions:excluded,note:"Source labels only, never a safe replacement. Dynamic filters, ordering, grants, mixed and indirect effects are not equivalence."},null,2));
 snapshot.dispose();
}finally{api.close()}
