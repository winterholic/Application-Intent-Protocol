INSERT INTO g_org(name) VALUES('Acme'),('Globex');
INSERT INTO g_member(org_id,name,email,role) VALUES(1,'Alice','alice@acme.test','OWNER'),(1,'Bob','bob@acme.test','MEMBER'),(1,'Vera','vera@acme.test','VIEWER'),(2,'Carol','carol@globex.test','ADMIN'),(2,'Dave','dave@globex.test','MEMBER');
INSERT INTO g_project(org_id,name,status,owner_id,version) VALUES(2,'Globex roadmap','ACTIVE',4,0);
INSERT INTO g_task(org_id,project_id,title,description,assignee_id,creator_id,status,priority,version) VALUES(2,1,'globex-secret-task','confidential',5,4,'TODO',3,0);
