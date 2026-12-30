import {registerHooks} from 'node:module';
registerHooks({resolve(s,c,next){if(s==='server-only')return {url:'data:text/javascript,export%20{}',shortCircuit:true};return next(s,c)}});
