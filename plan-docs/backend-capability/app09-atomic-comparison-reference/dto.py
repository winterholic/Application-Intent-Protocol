from pydantic import BaseModel,ConfigDict,Field
class Strict(BaseModel):
    model_config=ConfigDict(extra='forbid',strict=True)
class RequestIn(Strict):
    owner:int
    stock:int
    qty:int=Field(ge=1,le=5)
class CheckoutIn(Strict):
    request:int
class QuoteIn(Strict):
    request:int
    owner:int
    stock:int
    qty:int=Field(ge=1,le=5)
    unitQuote:int=Field(ge=1,le=100)
    quoteTotal:int=Field(ge=1,le=500)
    expectedAvailable:int=Field(ge=0,le=20)
    expectedRevision:int=Field(ge=1)
class BundleIn(Strict):
    key:str
    quote:QuoteIn
    late:bool=False
