package g06.storefront;
import jakarta.persistence.*;
@Entity(name="SfMember") @Table(name="g_member")
class Member {@Id Integer id;String name,role;}
@Entity(name="SfProduct") @Table(name="g_product")
class Product {@Id Integer id;String sku;Integer stock,price,cost;}
@Entity(name="SfOrder") @Table(name="g_order")
class Order {@Id Integer id;@Column(name="owner_id") Integer owner;Integer total,paid,reserved;String state;}
@Entity(name="SfLine") @Table(name="g_line")
class Line {@Id Integer id;@Column(name="order_id") Integer orderId;@Column(name="product_id") Integer product;Integer qty;@Column(name="unit_price") Integer unitPrice;}
@Entity(name="SfPayment") @Table(name="g_payment")
class Payment {@Id Integer id;@Column(name="order_id") Integer orderId;Integer amount;@Column(name="provider_ref") String providerRef;}
@Entity(name="SfReceipt") @Table(name="g_receipt")
class Receipt {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="actor_id") Integer actor;
 @Column(name="receipt_key") String key;
 @Column(name="request_digest") String digest;
 String result;
}
@Entity(name="SfAllocator") @Table(name="g_allocator")
class Allocator {@Id Integer id;@Column(name="next_order") Integer nextOrder;@Column(name="next_line") Integer nextLine;@Column(name="next_payment") Integer nextPayment;}
