package g06.community;
import jakarta.persistence.*;
@Entity(name="Member") @Table(name="g_member")
class Member {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 String name,role;
}
@Entity(name="Board") @Table(name="g_board")
class Board {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 String name;
}
@Entity(name="Post") @Table(name="g_post")
class Post {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="board_id") Integer board;
 @Column(name="author_id") Integer author;
 String title,body,status;
 Integer views,version,published;
}
@Entity(name="Comment") @Table(name="g_comment")
class Comment {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="post_id") Integer post;
 @Column(name="author_id") Integer author;
 String body;
 Integer hidden;
}
@Entity(name="Reaction") @Table(name="g_reaction")
class Reaction {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="post_id") Integer post;
 @Column(name="member_id") Integer member;
 Integer score;
}
@Entity(name="ViewReceipt") @Table(name="g_view_receipt")
class ViewReceipt {
 @Id @GeneratedValue(strategy=GenerationType.IDENTITY) Integer id;
 @Column(name="actor_id") Integer actor;
 @Column(name="receipt_key") String key;
 @Column(name="post_id") Integer post;
}
