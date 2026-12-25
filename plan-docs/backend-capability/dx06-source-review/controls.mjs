// ctx.data.read({ read:"Fake", select:["id"] }); 
export async function controls(input, ctx) {
 const s = 'ctx.data.read({read:"Fake",select:["id"]})';
 const mixed = await ctx.data.read({read:"Product",select:["id","price","stock"],filter:[{field:"id",op:"eq",value:input.key}]});
 await ctx.data.apply("Product","take",[]);
 await ctx.data.read({read:"Product",select:input.fields});
 await ctx.data.read({read:"Product",select:["id","id"]});
 const closure=async()=>ctx.data.read({read:"Nested",select:["id"]});
 const other=await input.other.data.read({read:"NotCtx",select:["id"]});
 return {mixed,s,closure,other};
}
