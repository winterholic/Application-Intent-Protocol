"""One app-specific route and presentation policy; scalar constraints/retry semantics are NOT duplicated here."""
RESOURCE='Task'
TRANSITION='Task.edit'
FIELDS=('id','title','description','assignee','priority','version')
STYLES=('fast','nest')
# Only local REST presentation: status+safe fixed text; native retry enum comes from diagnostics.
ERROR_PRESENTATION={
 'WIRE.UNAUTHENTICATED':(401,'Authentication required'),
 'WIRE.FORBIDDEN':(403,'Access denied'),
 'WIRE.MISSING_TARGET':(404,'Target unavailable'),
 'WIRE.BAD_VALUE':(422,'Invalid value'),
 'WIRE.BAD_REQUEST':(400,'Invalid request'),
 'WIRE.CONTRACT_REQUIRED':(400,'Contract required'),
 'WIRE.CONTRACT_MISMATCH':(409,'Contract mismatch'),
 'WIRE.CONFLICT':(409,'Conflicting state'),
 'WIRE.IDEMPOTENCY_MISMATCH':(409,'Conflicting request key'),
 'WIRE.ROWS_EXCEEDED':(422,'Read limit exceeded'),
 'WIRE.RATE_LIMITED':(429,'Too many requests'),
 'WIRE.DB_UNAVAILABLE':(503,'Service unavailable'),
 'WIRE.SERVER_BUSY':(503,'Service unavailable'),
 'WIRE.COMMIT_UNKNOWN':(503,'Outcome unknown; retain original request key'),
}
RESPONSE_HEADERS={
 'Cache-Control': {'required':True,'schema':{'type':'string','const':'private, no-store'}},
 'X-Request-Id':{'schema':{'type':'string','pattern':r'^[A-Za-z0-9._-]{1,100}$'}}
}
