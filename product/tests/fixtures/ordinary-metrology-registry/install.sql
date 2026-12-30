-- Test-only initial calibration registry. No conflict/update/repair path.
-- An already populated registry must fail atomically, never act as an upgrade.
BEGIN;
INSERT INTO ${S}.workbench(id,serial,tolerance,room) VALUES
  (21,'MX-21',8,'North bay');
INSERT INTO ${S}.workbench(id,serial,tolerance,room) VALUES
  (22,'MX-22',15,'Optical room');
INSERT INTO ${S}.gauge(id,label,bench_id,interval) VALUES
  (31,'dial-A',21,90),(32,'beam-B',22,180),(33,'reference-C',21,30);
COMMIT;
