INSERT INTO g_user(name,email) VALUES('Ann','ann@example.test'),('Ben','ben@example.test'),('Cat','cat@example.test'),('Dan','dan@example.test'),('Eve','eve@example.test'),('Fay','fay@example.test');
INSERT INTO g_org(name) VALUES('Acme'),('Beta');
INSERT INTO g_membership(org_id,user_id,role) VALUES(1,1,'OWNER'),(1,3,'ADMIN'),(1,2,'MEMBER'),(1,6,'MEMBER'),(2,4,'OWNER'),(2,1,'MEMBER'),(2,5,'MEMBER');
INSERT INTO g_doc(org_id,owner_id,title,body,internal_note,state,version) VALUES(2,4,'beta-draft','only dan and beta admins','beta-secret-note','DRAFT',0),(2,4,'beta-public','all beta members','beta-public-note','PUBLISHED',0);
