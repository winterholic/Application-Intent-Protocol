package g06.fixture;
import java.util.*;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.*;
@RestController
class FixtureController {
 final FixtureService service;
 FixtureController(FixtureService service){this.service=service;}
 @GetMapping("/orgs") Object orgs(@RequestHeader(value="Authorization",required=false) String auth){return service.orgs(auth);}
 @GetMapping("/users") Object users(@RequestHeader(value="Authorization",required=false) String auth){return service.users(auth);}
 @GetMapping("/tasks") Object tasks(@RequestHeader(value="Authorization",required=false) String auth,@RequestParam(value="task_id",required=false) Integer id){return service.tasks(auth,id);}
 @PostMapping("/projects") Object projects(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createProject(auth,b);}
 @PostMapping("/tasks") Object task(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createTask(auth,b);}
 @PatchMapping("/tasks/{id}") Object edit(@RequestHeader(value="Authorization",required=false) String auth,@RequestHeader(value="Idempotency-Key",required=false) String key,@PathVariable Integer id,@RequestBody Map<String,Object>b){return service.edit(auth,id,key,b);}
 @ExceptionHandler(FixtureService.Refusal.class) ResponseEntity<?> refusal(FixtureService.Refusal e){return ResponseEntity.status(e.status).body(Map.of("detail",Map.of("code",e.code)));}
}
