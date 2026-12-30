package g06.teamdocs;
import jakarta.persistence.*;
@Entity(name="TdUser") @Table(name="g_user")
class User {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 String name,email;
}
@Entity(name="TdOrg") @Table(name="g_org")
class Org {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 String name;
}
@Entity(name="TdMembership") @Table(name="g_membership")
class Membership {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="org_id") Integer org;
 @Column(name="user_id") Integer user;
 String role;
}
@Entity(name="TdDoc") @Table(name="g_doc")
class Doc {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="org_id") Integer org;
 @Column(name="owner_id") Integer owner;
 String title,body,state;
 @Column(name="internal_note") String internalNote;
 Integer version;
}
@Entity(name="TdShare") @Table(name="g_doc_share")
class Share {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="doc_id") Integer doc;
 @Column(name="grantee_id") Integer grantee;
 @Column(name="\"grant\"") String permission;
}
