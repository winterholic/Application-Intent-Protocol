from fastapi import Header,HTTPException
# Explicit fictitious local credentials, no external provider.
PRINCIPALS={'fixture-owner':1,'fixture-other':2,'fixture-gateway':3}
def actor(authorization:str|None=Header(default=None)):
    key=authorization.removeprefix('Bearer ') if authorization else ''
    if key not in PRINCIPALS:raise HTTPException(403,detail={'code':'FORBIDDEN'})
    return PRINCIPALS[key]
