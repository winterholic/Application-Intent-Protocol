package g06.orders;
import jakarta.persistence.*;
@Entity(name="OrdMember") @Table(name="g_member")
class Member {@Id Integer id;String name;}
@Entity(name="OrdProduct") @Table(name="g_product")
class Product {@Id Integer id;String sku;Integer stock,price;}
@Entity(name="OrdOrder") @Table(name="g_order")
class Order {@Id Integer id;@Column(name="owner_id") Integer owner;Integer total,placed;}
@Entity(name="OrdLine") @Table(name="g_line")
class Line {@Id Integer id;@Column(name="order_id") Integer orderId;@Column(name="product_id") Integer product;Integer qty;@Column(name="unit_price") Integer unitPrice;}
@Entity(name="OrdReceipt") @Table(name="g_receipt")
class Receipt {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="actor_id") Integer actor;
 @Column(name="receipt_key") String key;
 @Column(name="request_digest") String digest;
 String result;
}
@Entity(name="OrdAllocator") @Table(name="g_allocator")
class Allocator {@Id Integer id;@Column(name="next_order") Integer nextOrder;@Column(name="next_line") Integer nextLine;}
