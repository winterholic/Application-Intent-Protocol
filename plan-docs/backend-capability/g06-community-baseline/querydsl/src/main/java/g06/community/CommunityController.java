package g06.community;
import java.util.*;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.*;
@RestController
class CommunityController {
 final CommunityService service;
 CommunityController(CommunityService s){this.service=s;}
 @GetMapping("/posts") Object posts(@RequestHeader(value="Authorization",required=false) String auth,
  @RequestParam(required=false) Integer id,@RequestParam(required=false) Integer board,
  @RequestParam(value="min_views",required=false) Integer minViews,@RequestParam(defaultValue="id") String sort,
  @RequestParam(defaultValue="20") Integer limit,@RequestParam(value="after_views",required=false) Integer av,
  @RequestParam(value="after_id",required=false) Integer aid){return service.posts(auth,id,board,minViews,sort,limit,av,aid);}
 @PostMapping("/posts") Object create(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createPost(auth,b);}
 @PostMapping("/posts/{action}") Object transition(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable String action,@RequestBody Map<String,Object>b){return service.transition(auth,action,b);}
 @PostMapping("/posts/{id}/view") Object view(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable Integer id,@RequestHeader(value="Idempotency-Key",required=false) String key){return service.view(auth,id,key);}
 @GetMapping("/comments") Object comments(@RequestHeader(value="Authorization",required=false) String auth,@RequestParam(required=false) Integer post,@RequestParam(defaultValue="100") Integer limit,@RequestParam(defaultValue="0") Integer offset){return service.comments(auth,post,limit,offset);}
 @PostMapping("/comments") Object comment(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createComment(auth,b);}
 @PostMapping("/comments/{id}/hide") Object hide(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable Integer id){return service.hideComment(auth,id);}
 @PostMapping("/reactions") Object reaction(@RequestHeader(value="Authorization",required=false) String auth,@RequestBody Map<String,Object>b){return service.createReaction(auth,b);}
 @GetMapping("/posts/{id}/detail") Object detail(@RequestHeader(value="Authorization",required=false) String auth,@PathVariable Integer id){return service.detail(auth,id);}
 @GetMapping("/boards") Object boards(@RequestHeader(value="Authorization",required=false) String auth){return service.boards(auth);}
 @ExceptionHandler(CommunityService.Refusal.class) ResponseEntity<?> refusal(CommunityService.Refusal e){return ResponseEntity.status(e.status).body(Map.of("detail",Map.of("code",e.code)));}
}
