package g06.storefront;
import java.util.*;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.*;
@RestController
class StorefrontController {
 final StorefrontService service;
 StorefrontController(StorefrontService s){service=s;}
 @PostMapping("/checkout") Object checkout(@RequestHeader(value="Authorization",required=false) String a,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.checkout(a,k,b);}
 @PostMapping("/probe-json") Object probe(@RequestHeader(value="Authorization",required=false) String a,@RequestBody Map<String,Object>b){return service.probe(a,b);}
 @PostMapping("/payment-callback") Object payment(@RequestHeader(value="Authorization",required=false) String a,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.payment(a,k,b);}
 @PostMapping("/orders/{id}/pay") Object pay(@RequestHeader(value="Authorization",required=false) String a,@PathVariable Integer id,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.directPay(a,id,k,b);}
 @PostMapping("/orders/{id}/ship") Object ship(@RequestHeader(value="Authorization",required=false) String a,@PathVariable Integer id,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.ship(a,id,k,b);}
 @PostMapping("/orders/{id}/cancel") Object cancel(@RequestHeader(value="Authorization",required=false) String a,@PathVariable Integer id,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.cancel(a,id,k,b);}
 @GetMapping("/orders") Object orders(@RequestHeader(value="Authorization",required=false) String a,@RequestParam(required=false) Integer id){return service.orders(a,id);}
 @PostMapping("/orders") Object empty(@RequestHeader(value="Authorization",required=false) String a,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.empty(a,k,b);}
 @GetMapping("/lines") Object lines(@RequestHeader(value="Authorization",required=false) String a,@RequestParam(value="order",required=false) Integer id){return service.lines(a,id);}
 @PostMapping("/lines") Object addLine(@RequestHeader(value="Authorization",required=false) String a,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.addLine(a,k,b);}
 @GetMapping("/products") Object products(@RequestHeader(value="Authorization",required=false) String a,@RequestParam(required=false) Integer id){return service.products(a,id);}
 @PostMapping("/products/{id}/receive") Object receive(@RequestHeader(value="Authorization",required=false) String a,@PathVariable Integer id,@RequestHeader(value="Idempotency-Key",required=false) String k,@RequestBody Map<String,Object>b){return service.receive(a,id,k,b);}
 @PostMapping("/internal/{action}") Object internal(@RequestHeader(value="Authorization",required=false) String a){return service.internal(a);}
 @GetMapping("/fixture-receipts/{key}") Object receipt(@RequestHeader(value="Authorization",required=false) String a,@PathVariable String key){return service.receipt(a,key);}
 @ExceptionHandler(StorefrontService.Refusal.class) ResponseEntity<?> refusal(StorefrontService.Refusal e){return ResponseEntity.status(e.status).body(Map.of("detail",Map.of("code",e.code)));}
}
