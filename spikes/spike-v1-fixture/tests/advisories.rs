use spike_v1_fixture::{load_str, Form};

const OPEN_AGGREGATE: &str = r#"
actor Member
access allMembers(a: Member) = true
resource Member {
  fields { id: Uuid; owner: Member; name: Text(1..100) }
  rows read when owner = actor
  aggregate nameCount: Int {
    source Member
    sourceAccess allMembers(actor)
    callerFilter read
    rowOutput none
    release count public
  }
  expose aggregate nameCount
}
"#;

fn codes(src: &str) -> Vec<&'static str> {
    match load_str(src, Form::A) {
        Ok(checked) => checked.advisories.iter().map(|d| d.code).collect(),
        Err(ds) => ds.iter().map(|d| d.code).collect(),
    }
}

fn is_rejected(src: &str) -> bool {
    load_str(src, Form::A).is_err()
}

#[test]
fn caller_filter_read_without_where_is_an_error_when_source_has_row_policy() {
    // 감사 §6.2: 수정 전에는 통과해 숨은 행의 필드 값을 filter로 셀 수 있었다.
    assert_eq!(codes(OPEN_AGGREGATE), ["DEF.CALLER_FILTER_POLICY_REQUIRED"]);
}

#[test]
fn a_where_that_implies_the_row_policy_closes_the_oracle() {
    let same = OPEN_AGGREGATE.replace("    callerFilter read", "    where owner = actor\n    callerFilter read");
    assert!(codes(&same).is_empty(), "정책과 같은 where는 오류도 경고도 없다: {:?}", codes(&same));

    let narrower = OPEN_AGGREGATE.replace("    callerFilter read", "    where owner = actor and name = \"x\"\n    callerFilter read");
    assert!(!is_rejected(&narrower), "정책을 AND 항으로 포함한 더 좁은 where는 통과");

    let reordered = OPEN_AGGREGATE.replace("    callerFilter read", "    where name = \"x\" and owner = actor\n    callerFilter read");
    assert!(!is_rejected(&reordered), "AND 항 순서는 상관없다");
}

#[test]
fn a_where_that_does_not_imply_the_row_policy_is_rejected() {
    for wrong in ["where name = \"x\"", "where owner = actor or name = \"x\"", "where true", "where owner != actor"] {
        let src = OPEN_AGGREGATE.replace("    callerFilter read", &format!("    {wrong}\n    callerFilter read"));
        assert_eq!(codes(&src), ["DEF.CALLER_FILTER_POLICY_REQUIRED"], "{wrong}");
    }
}

#[test]
fn one_branch_of_an_or_policy_is_enough_for_where() {
    let admin = r#"
actor Member
predicate isAdmin(a: Member) = a.admin = true
access adminOnly(a: Member) = isAdmin(a)
resource Member {
  fields { id: Uuid; admin: Bool; name: Text(1..100) }
  rows read when id = actor or isAdmin(actor)
  aggregate total: Int {
    source Member
    sourceAccess adminOnly(actor)
    where isAdmin(actor)
    callerFilter read
    rowOutput none
    release count public
  }
  expose aggregate total
}
"#;
    assert!(codes(admin).is_empty(), "{:?}", codes(admin));
    let other_branch = admin.replace("where isAdmin(actor)", "where id = actor");
    assert!(codes(&other_branch).is_empty(), "다른 OR 가지도 정책을 함의한다");
    let wrong = admin.replace("where isAdmin(actor)", "where name = \"x\"");
    assert_eq!(codes(&wrong), ["DEF.CALLER_FILTER_POLICY_REQUIRED"]);
}

#[test]
fn caller_filter_read_is_free_when_the_source_has_no_row_policy_or_the_filter_is_off() {
    let no_policy = OPEN_AGGREGATE.replace("  rows read when owner = actor\n", "");
    assert!(!is_rejected(&no_policy), "원본에 rows read가 없으면 새 오류의 대상이 아니다");
    let none = OPEN_AGGREGATE.replace("callerFilter read", "callerFilter none");
    assert!(!is_rejected(&none));
}

#[test]
fn a_count_without_where_reports_the_public_count_advisory_and_keeps_the_facts() {
    let none = OPEN_AGGREGATE.replace("callerFilter read", "callerFilter none");
    let checked = load_str(&none, Form::A).expect("공개 count는 오류가 아니다");
    let advisories: Vec<_> = checked.advisories.iter().map(|d| d.code).collect();
    assert_eq!(advisories, ["DEF.ADVISORY_PUBLIC_COUNT"]);
    let message = &checked.advisories[0].msg;
    assert!(message.contains("nameCount") && message.contains("rows read"), "{message}");
    // 명시한 공개 count: facts의 where는 null이고 `countScope: public`이 원본 정책 없이 세라고 알린다.
    let facts = &checked.execution["resources"]["Member"]["aggregates"]["nameCount"];
    assert!(facts["where"].is_null() && facts["countScope"] == "public", "{facts}");

    let scoped = none.replace("    callerFilter none", "    where owner = actor\n    callerFilter none");
    assert!(codes(&scoped).is_empty(), "where가 있으면 공개 count 경고가 없다");
}

#[test]
fn explicit_where_and_facereview_have_no_error_and_only_the_documented_advisories() {
    let facereview = include_str!("../../../product/tests/fixtures/facereview-mysql/facereview.aip");
    let checked = load_str(facereview, Form::A).expect("FaceReview definition");
    let anchors: Vec<_> = checked.advisories.iter().map(|d| (d.code, d.msg.split('`').nth(1).unwrap_or(""))).collect();
    // 뒤의 둘은 P1 정책 작성 경고다(p1-sema-notes.md 분류): 관리자가 `is_deleted`를 정해 만든 Video는 자기에게 안 보일 수 있고,
    // Comment는 `is_deleted`를 채우는 값이 정의에 없다. 둘 다 오류가 아니다.
    assert_eq!(
        anchors,
        [
            ("DEF.ADVISORY_PUBLIC_COUNT", "watchCount"),
            ("DEF.ADVISORY_PUBLIC_COUNT", "commentCount"),
            ("DEF.ADVISORY_PUBLIC_COUNT", "likeCount"),
            ("DEF.ADVISORY_WRITE_WIDER_THAN_READ", "Video"),
            ("DEF.ADVISORY_WRITE_WIDER_THAN_READ", "Comment"),
        ]
    );
}

#[test]
fn unsupported_forms_name_what_is_allowed_without_mentioning_spike() {
    let bad_filter = OPEN_AGGREGATE.replace("callerFilter read", "callerFilter bad");
    let bad_row_output = OPEN_AGGREGATE.replace("rowOutput none", "rowOutput rows");
    for src in [bad_filter, bad_row_output] {
        let ds = load_str(&src, Form::A).err().expect("rejected");
        let message = ds.iter().map(|d| d.msg.clone()).collect::<Vec<_>>().join("; ");
        assert!(message.contains("지원하지 않음") && message.contains("허용"), "{message}");
        assert!(!message.to_lowercase().contains("spike"), "{message}");
    }
}

// A-01(F1): `where`가 호출자의 `input`을 쓰는 count는 원본 `rows read`를 적용하지 않아, 호출자가 input을 바꿔 가며
// 읽을 수 없는 행의 필드 값 분포를 센다(이분 탐색). 응답 값은 공개 count 계약대로 두고 경고만 낸다.
const INPUT_COUNT: &str = r#"
actor Member
access allMembers(a: Member) = true
access ofName(a: Member, n: Int) = true
resource Member {
  fields { id: Uuid; owner: Member; name: Text(1..100); score: Int }
  rows read when owner = actor
  aggregate probe: Int {
    input { n: Int }
    source Member
    sourceAccess allMembers(actor)
    where score >= input.n
    callerFilter none
    rowOutput none
    release count public
  }
  expose aggregate probe
}
"#;

fn advisory_aggregates(src: &str, code: &str) -> Vec<String> {
    let checked = load_str(src, Form::A).unwrap_or_else(|ds| panic!("{:?}", ds.iter().map(|d| (d.code, d.msg.clone())).collect::<Vec<_>>()));
    checked.advisories.iter().filter(|d| d.code == code).map(|d| d.msg.split('`').nth(1).unwrap_or("").to_string()).collect()
}

#[test]
fn a_count_whose_where_reads_input_reports_the_input_probe_advisory_and_keeps_the_facts() {
    let checked = load_str(INPUT_COUNT, Form::A).expect("공개 count는 오류가 아니다");
    let codes: Vec<_> = checked.advisories.iter().map(|d| d.code).collect();
    assert_eq!(codes, ["DEF.ADVISORY_PUBLIC_COUNT_INPUT"], "where 없는 count 경고와 다른 코드, 한 번만");
    let message = &checked.advisories[0].msg;
    assert!(message.contains("probe") && message.contains("input") && message.contains("rows read"), "{message}");
    // 응답 의미와 계약 digest 입력(facts)은 그대로다. 경고는 facts에 키를 더하지 않는다.
    let facts = &checked.execution["resources"]["Member"]["aggregates"]["probe"];
    assert!(
        facts["where"].is_object() && facts["release"] == "count" && facts["callerFilter"] == "none" && facts["countScope"] == "public",
        "{facts}"
    );
}

#[test]
fn the_input_probe_advisory_follows_the_row_policy_and_the_guard() {
    // sum은 원본 행 정책을 다시 걸어 값을 내보내므로 대상이 아니다.
    let sum = INPUT_COUNT.replace("release count public", "release sum(score)");
    assert!(advisory_aggregates(&sum, "DEF.ADVISORY_PUBLIC_COUNT_INPUT").is_empty());
    // where가 원본 행 정책을 함의하면 센 행은 모두 읽을 수 있는 행이다.
    let implied = INPUT_COUNT.replace("where score >= input.n", "where owner = actor and score >= input.n");
    assert!(advisory_aggregates(&implied, "DEF.ADVISORY_PUBLIC_COUNT_INPUT").is_empty());
    // `rows read when true`는 숨은 행이 없다.
    let open = INPUT_COUNT.replace("rows read when owner = actor", "rows read when true");
    assert!(advisory_aggregates(&open, "DEF.ADVISORY_PUBLIC_COUNT_INPUT").is_empty());
    // rows read가 없으면 모든 행이 호출자에게 보이지 않는다. 그래도 센다.
    let denied = INPUT_COUNT.replace("  rows read when owner = actor\n", "");
    assert_eq!(advisory_aggregates(&denied, "DEF.ADVISORY_PUBLIC_COUNT_INPUT"), ["probe"]);
    // where에 input이 없는 count(서버 상수 비교)는 호출자가 값을 고르지 못해 이 경고의 대상이 아니다.
    let constant = INPUT_COUNT.replace("input { n: Int }\n    ", "").replace("score >= input.n", "score >= 3");
    assert!(advisory_aggregates(&constant, "DEF.ADVISORY_PUBLIC_COUNT_INPUT").is_empty());
    // sourceAccess guard가 where가 쓰는 input을 받으면 호출자가 값을 고를 수 있는 범위를 guard가 정한다(구조 판정).
    let guarded = INPUT_COUNT.replace("sourceAccess allMembers(actor)", "sourceAccess ofName(actor, input.n)");
    assert!(advisory_aggregates(&guarded, "DEF.ADVISORY_PUBLIC_COUNT_INPUT").is_empty());
    // guard가 다른 input만 받으면 where의 input은 여전히 자유롭다.
    let other = INPUT_COUNT
        .replace("input { n: Int }", "input { n: Int; m: Int }")
        .replace("sourceAccess allMembers(actor)", "sourceAccess ofName(actor, input.m)");
    assert_eq!(advisory_aggregates(&other, "DEF.ADVISORY_PUBLIC_COUNT_INPUT"), ["probe"]);
    // 같은 정의가 where 없는 count와 겹치지 않는다: where가 없으면 기존 경고만 낸다.
    let nowhere = INPUT_COUNT.replace("input { n: Int }\n    ", "").replace("    where score >= input.n\n", "");
    assert_eq!(codes(&nowhere), ["DEF.ADVISORY_PUBLIC_COUNT"]);
}

#[test]
fn a_default_count_applies_the_row_policy_so_no_oracle_or_probe_exists() {
    // 기본 count는 원본 `rows read`를 걸어 센다(fail-closed). 호출자 filter 오라클과 input 탐침이 닫혀 오류도 경고도 없다.
    let default = OPEN_AGGREGATE.replace("release count public", "release count");
    assert!(codes(&default).is_empty(), "callerFilter read + 기본 count: {:?}", codes(&default));
    let probe = INPUT_COUNT.replace("release count public", "release count");
    assert!(codes(&probe).is_empty(), "input where + 기본 count: {:?}", codes(&probe));
    // 기본 count의 facts에는 새 키가 없다: 기존 배포의 실행 digest는 그대로다.
    let checked = load_str(&default, Form::A).expect("accepted");
    let facts = &checked.execution["resources"]["Member"]["aggregates"]["nameCount"];
    assert!(facts.get("countScope").is_none() && facts["release"] == "count", "{facts}");
    // 같은 정의를 공개로 바꾸면 오라클 오류가 되살아난다(명시 공개 + callerFilter read + 정책 불함의).
    assert_eq!(codes(&OPEN_AGGREGATE), ["DEF.CALLER_FILTER_POLICY_REQUIRED"]);
}

#[test]
fn a_default_count_over_a_source_without_row_policy_says_it_is_always_zero() {
    let no_policy = OPEN_AGGREGATE.replace("release count public", "release count").replace(
        "  rows read when owner = actor
",
        "",
    );
    assert_eq!(codes(&no_policy), ["DEF.ADVISORY_COUNT_SOURCE_UNREADABLE"]);
    // 공개로 명시하면 같은 모집단을 센다. where 없는 공개 count 경고가 대신 붙는다.
    let public = OPEN_AGGREGATE.replace("callerFilter read", "callerFilter none").replace(
        "  rows read when owner = actor
",
        "",
    );
    assert_eq!(codes(&public), ["DEF.ADVISORY_PUBLIC_COUNT"]);
}

#[test]
fn count_public_is_the_same_fact_in_every_authoring_form() {
    use serde_json::json;
    use spike_v1_fixture::digest;
    let text = OPEN_AGGREGATE.replace("callerFilter read", "where owner = actor or name = \"x\"\n    callerFilter none");
    let expected = load_str(&text, Form::A).expect("A form").execution;
    assert_eq!(expected["resources"]["Member"]["aggregates"]["nameCount"]["countScope"], "public");
    let definition = |release: &str| {
        json!({
            "actor": "Member",
            "access": {"allMembers": {"params": {"a": "Member"}, "guard": "true"}},
            "resources": {"Member": {
                "fields": {"id": "Uuid", "owner": "Member", "name": "Text(1..100)"},
                "rows": "owner = actor",
                "aggregates": {"nameCount": {
                    "type": "Int", "source": "Member", "sourceAccess": "allMembers(actor)", "where": "owner = actor or name = \"x\"",
                    "callerFilter": "none", "rowOutput": "none", "release": release
                }},
                "exposeAggregate": ["nameCount"]
            }}
        })
    };
    let host = |value: &serde_json::Value, form: Form| {
        let data = serde_json::to_string(value).expect("json");
        let src = match form {
            Form::HTs => format!("import {{ define }} from '@aip/define';\nexport const spec = define({data});"),
            _ => format!("from aip.define import define\nSPEC = define({})", data.replace(":true", ":True").replace(":false", ":False")),
        };
        load_str(&src, form)
    };
    for form in [Form::HTs, Form::HPy] {
        match host(&definition("count public"), form) {
            Ok(checked) => {
                assert_eq!(checked.execution, expected, "{form:?}");
                assert_eq!(digest(&checked.execution), digest(&expected));
            }
            Err(e) => panic!("{form:?}: {:?}", e.iter().map(|d| (d.code, d.msg.clone())).collect::<Vec<_>>()),
        }
    }
    for form in [Form::ETs, Form::EPy] {
        let src = match form {
            Form::ETs => format!("import {{ aip }} from '@aip/define';\nexport default aip`{text}`;"),
            _ => format!("from aip.define import aip\nSPEC = aip('''{text}''')"),
        };
        assert_eq!(load_str(&src, form).expect("E form").execution, expected, "{form:?}");
    }
    // 기본 count는 호스트 형식에서도 새 키가 없다.
    let plain = host(&definition("count"), Form::HTs).expect("plain count");
    assert!(plain.execution["resources"]["Member"]["aggregates"]["nameCount"].get("countScope").is_none());
}
