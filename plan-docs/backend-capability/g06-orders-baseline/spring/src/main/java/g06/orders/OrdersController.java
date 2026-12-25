package g06.orders;
import java.util.*;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.*;
@RestController
class OrdersController {
 final OrdersService service;
 OrdersController(OrdersService service){this.service=service;}
 @GetMapping("/products") Object products(@RequestHeader(value="Authorization",required=false) String auth){return service.products(auth);}
 @GetMapping("/orders") Object orders(@RequestHeader(value="Authorization",required=false) String auth){return service.orders(auth);}
 @GetMapping("/lines") Object lines(@RequestHeader(value="Authorization",required=false) String auth,@RequestParam(value="order",required=false) Integer id){return service.lines(auth,id);}
 @PostMapping("/bundle") Object bundle(@RequestHeader(value="Authorization",required=false) String auth,@RequestHeader(value="Idempotency-Key",required=false) String key,@RequestBody Map<String,Object>b){return service.bundle(auth,key,b);}
 @ExceptionHandler(OrdersService.Refusal.class) ResponseEntity<?> refusal(OrdersService.Refusal e){return ResponseEntity.status(e.status).body(Map.of("detail",Map.of("code",e.code)));}
}
