package g06.teamdocs;
import java.util.*;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.*;
@RestController
class TeamdocsController {
 final TeamdocsService service;
 TeamdocsController(TeamdocsService service){this.service=service;}
 @GetMapping("/orgs") Object orgs(@RequestHeader(value="Authorization",required=false) String auth){return service.orgs(auth);}
 @GetMapping("/users") Object users(@RequestHeader(value="Authorization",required=false) String auth){return service.users(auth);}
 @PostMapping("/memberships") Object membershipCreate(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createMembership(auth,b);}
 @PostMapping("/memberships/{id}/{action}") Object membership(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable Integer id,@PathVariable String action){return service.membership(auth,id,action);}
 @GetMapping("/docs") Object docs(@RequestHeader(value="Authorization",required=false) String auth,@RequestParam(required=false) Integer id){return service.docs(auth,id);}
 @PostMapping("/docs") Object docCreate(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createDoc(auth,b);}
 @PostMapping("/docs/{id}/{action}") Object docTransition(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable Integer id,@PathVariable String action,@RequestBody(required=false) Map<String,Object>b){return service.transition(auth,id,action,b);}
 @GetMapping("/docs/{id}/detail") Object detail(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable Integer id){return service.detail(auth,id);}
 @GetMapping("/shares") Object shares(@RequestHeader(value="Authorization",required=false) String auth,@RequestParam(required=false) Integer doc){return service.shares(auth,doc);}
 @PostMapping("/shares") Object shareCreate(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createShare(auth,b);}
 @PostMapping("/shares/{id}/{action}") Object shareTransition(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable Integer id,@PathVariable String action,@RequestBody(required=false) Map<String,Object>b){return service.shareTransition(auth,id,action,b);}
 @ExceptionHandler(TeamdocsService.Refusal.class) ResponseEntity<?> refusal(TeamdocsService.Refusal e){return ResponseEntity.status(e.status).body(Map.of("detail",Map.of("code",e.code)));}
}
