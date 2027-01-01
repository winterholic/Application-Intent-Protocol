-- Private physical feasibility probe ONLY. Run in a disposable PostgreSQL DB.
-- Not AIP-generated DDL, migration, adoption, HTTP or SDK acceptance evidence.
\set ON_ERROR_STOP on
BEGIN;
CREATE TEMP TABLE scalar_candidate (
  id bigint PRIMARY KEY,
  exact bigint NOT NULL,
  approx double precision NULL,
  CHECK (approx IS NULL OR approx NOT IN (
    'NaN'::double precision, 'Infinity'::double precision, '-Infinity'::double precision
  ))
);
INSERT INTO scalar_candidate VALUES
  (1,-9223372036854775808,'-1.7976931348623157e308'::double precision),
  (2,-9007199254740993,'-0.125'::double precision),
  (3,-1,'-4.9406564584124654e-324'::double precision),
  (4,0,'-0'::double precision),
  (5,1,'4.9406564584124654e-324'::double precision),
  (6,9007199254740993,'0.125'::double precision),
  (7,9223372036854775807,'1.7976931348623157e308'::double precision),
  (8,3,NULL);
DO $$
DECLARE
  actual text[];
  bad text;
BEGIN
  SELECT array_agg(exact::text ORDER BY id) INTO actual FROM scalar_candidate;
  IF actual IS DISTINCT FROM ARRAY['-9223372036854775808','-9007199254740993','-1','0','1','9007199254740993','9223372036854775807','3'] THEN
    RAISE EXCEPTION 'unexpected exact bigint text projection';
  END IF;
  SELECT array_agg(encode(float8send(approx),'hex') ORDER BY id) INTO actual FROM scalar_candidate;
  IF actual IS DISTINCT FROM ARRAY['ffefffffffffffff','bfc0000000000000','8000000000000001','8000000000000000','0000000000000001','3fc0000000000000','7fefffffffffffff',NULL]::text[] THEN
    RAISE EXCEPTION 'unexpected finite binary64 physical encoding: %', actual;
  END IF;
  FOR bad IN SELECT unnest(ARRAY['NaN','Infinity','-Infinity']) LOOP
    BEGIN
      INSERT INTO scalar_candidate VALUES (99,9,bad::double precision);
      RAISE EXCEPTION 'unexpected nonfinite acceptance';
    EXCEPTION WHEN check_violation THEN
      NULL;
    END;
  END LOOP;
  IF EXISTS(SELECT 1 FROM scalar_candidate WHERE id=99) THEN
    RAISE EXCEPTION 'unexpected nonfinite residue';
  END IF;
  IF (SELECT array_agg(id ORDER BY approx ASC NULLS LAST,id) FROM scalar_candidate) IS DISTINCT FROM ARRAY[1,2,3,4,5,6,7,8]::bigint[] THEN
    RAISE EXCEPTION 'unexpected finite numeric order';
  END IF;
  IF json_typeof(json_build_object('v', 'NaN'::double precision)->'v') <> 'string'
    OR json_typeof(json_build_object('v', 'Infinity'::double precision)->'v') <> 'string' THEN
    RAISE EXCEPTION 'unexpected JSON nonfinite representation';
  END IF;
  IF (SELECT encode(float8send(CASE WHEN approx=0 THEN 0::double precision ELSE approx END),'hex') FROM scalar_candidate WHERE id=4) IS DISTINCT FROM '0000000000000000' THEN
    RAISE EXCEPTION 'unexpected prospective signed-zero normalization';
  END IF;
END $$;
SELECT json_agg(json_build_object(
  'id',id::text,
  'exact',exact::text,
  'physicalBits',encode(float8send(approx),'hex'),
  'approx',CASE WHEN approx=0 THEN 0::double precision ELSE approx END
) ORDER BY approx ASC NULLS LAST,id) FROM scalar_candidate;
SELECT json_build_object(
  'nonfiniteRepresentation',json_build_object('nan','NaN'::double precision,'inf','Infinity'::double precision),
  'candidateRows',count(*), 'candidateFiniteConstraint','three nonfinite values refused'
) FROM scalar_candidate;
ROLLBACK;
