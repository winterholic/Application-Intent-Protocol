// Dependency resolution only; never alter original bytes or computation.
// Next exact alias: @ds/engine -> vendor/.../engine/index.mjs.
// Next TS extensionless path and JSON module behavior adapted to native Node.
import { registerHooks } from 'node:module';
import { existsSync,statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
const root=new URL('./original/',import.meta.url);
registerHooks({
 resolve(s,c,next){
  if(s==='@ds/engine')return next(new URL('vendor/merrivoo-design-system/engine/index.mjs',root).href,c);
  if(c.parentURL?.startsWith(root.href)&&s.startsWith('.')){
   const u=new URL(s,c.parentURL);
   if(!/\.[cm]?[jt]s$|\.json$/.test(u.pathname)){
    const p=fileURLToPath(u);
    if(existsSync(p+'.ts'))s=u.href+'.ts';
    else if(existsSync(p)&&statSync(p).isDirectory()&&existsSync(p+'/index.ts'))s=new URL(u.href.replace(/\/$/,'')+'/index.ts').href;
   }
  }
  if(s.endsWith('.json'))return next(s,{...c,importAttributes:{...c.importAttributes,type:'json'}});
  return next(s,c);
 },
 load(url,c,next){
  if(url.startsWith(root.href)&&url.endsWith('.json'))return next(url,{...c,importAttributes:{...c.importAttributes,type:'json'}});
  return next(url,c);
 }
});
