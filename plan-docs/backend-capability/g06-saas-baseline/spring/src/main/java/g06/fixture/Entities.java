package g06.fixture;
import jakarta.persistence.*;
@Entity(name="Org") @Table(name="g_org")
class Org {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 String name;
}
@Entity(name="Member") @Table(name="g_member")
class Member {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="org_id") Integer org;
 String name,email,role;
}
@Entity(name="Project") @Table(name="g_project")
class Project {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="org_id") Integer org;
 String name,status;
 @Column(name="owner_id") Integer owner;
 Integer version;
}
@Entity(name="Task") @Table(name="g_task")
class Task {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="org_id") Integer org;
 @Column(name="project_id") Integer project;
 String title,description,status;
 @Column(name="assignee_id") Integer assignee;
 @Column(name="creator_id") Integer creator;
 Integer priority,version;
}
@Entity(name="Receipt") @Table(name="g_receipt")
class Receipt {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="actor_id") Integer actor;
 @Column(name="receipt_key") String key;
 @Column(name="request_digest") String digest;
 @Column(name="result_version") Integer resultVersion;
 @Column(name="result_task") Integer resultTask;
}
