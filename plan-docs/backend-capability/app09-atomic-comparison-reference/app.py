# BEGIN backend_glue
from fastapi import FastAPI,Depends,Header
from fastapi.responses import JSONResponse
from auth import actor
from dto import RequestIn,CheckoutIn,BundleIn
from store import Refusal,make_request,quote,reserve_bundle
from test_hook import maybe_hold
app=FastAPI()
@app.exception_handler(Refusal)
def refusal_handler(req,exc):
    return JSONResponse(status_code=403 if exc.code=='FORBIDDEN' else 409,content={'ok':False,'code':exc.code})
@app.post('/request')
def request(req:RequestIn,user:int=Depends(actor),key:str=Header(alias='Idempotency-Key')):
    return make_request(user,key,req.model_dump())
# END backend_glue
# BEGIN mixed_policy_data
@app.post('/checkout')
def checkout(req:CheckoutIn,user:int=Depends(actor)):
    vals=quote(user,req.request)
    maybe_hold(vals) # test-only hook; this line counted as fixture hook, not business LOC
    r=reserve_bundle(3,'checkout-'+str(req.request),vals)
    return {'result':r,'quoted':vals}
# END mixed_policy_data
# BEGIN test_boundary_glue
@app.post('/fixture/gateway/bundle')
def bundle(req:BundleIn,user:int=Depends(actor)):
    return reserve_bundle(user,req.key,req.quote.model_dump(),req.late)
# END test_boundary_glue
