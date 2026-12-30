//! Every catalog row here is a synthetic regression fixture, not a database observation.
use aip_migrate::mysql_catalog::{CatalogDefault, ColumnRow, ForeignKeyRow, IndexRow, LogicalType, normalize_foreign_keys, normalize_table};

fn column(name: &str, data_type: &str, column_type: &str) -> ColumnRow {
    ColumnRow {
        name: name.into(),
        ordinal_position: 1,
        data_type: data_type.into(),
        column_type: column_type.into(),
        is_nullable: "NO".into(),
        column_default: None,
        extra: String::new(),
        generation_expression: String::new(),
        collation_name: None,
    }
}

#[test]
fn preserves_ordered_primary_keys_unsigned_enum_and_boolean_semantics() {
    let mut id = column("tenant_id", "int", "int unsigned");
    id.ordinal_position = 1;
    let mut code = column("code", "enum", "enum('GENERAL','ADMIN')");
    code.ordinal_position = 2;
    let mut active = column("active", "tinyint", "tinyint(1)");
    active.ordinal_position = 3;
    let mut tiny_counter = column("counter", "tinyint", "tinyint(1) unsigned");
    tiny_counter.ordinal_position = 4;

    let table = normalize_table(
        "membership",
        vec![id, code, active, tiny_counter],
        vec![IndexRow::column("PRIMARY", 0, 2, "code"), IndexRow::column("PRIMARY", 0, 1, "tenant_id")],
    )
    .expect("synthetic INFORMATION_SCHEMA rows should normalize");

    assert_eq!(table.indexes[0].columns, ["tenant_id", "code"]);
    assert!(table.indexes[0].primary);
    assert_eq!(table.columns[0].logical_type, LogicalType::Integer { bits: 32, unsigned: true, display_width: None, boolean_alias: false });
    assert_eq!(table.columns[1].logical_type, LogicalType::Enum(vec!["GENERAL".into(), "ADMIN".into()]));
    assert_eq!(table.columns[2].logical_type, LogicalType::Integer { bits: 8, unsigned: false, display_width: Some(1), boolean_alias: true });
    assert_eq!(table.columns[3].logical_type, LogicalType::Integer { bits: 8, unsigned: true, display_width: Some(1), boolean_alias: true });
    assert!(table.diagnostics.iter().any(|d| d.field == "active" && d.reason.contains("not constrained to 0/1")));
}

#[test]
fn preserves_nullable_default_and_generated_flags_and_reports_unrepresentable_details() {
    let mut nullable = column("nickname", "varchar", "varchar(80)");
    nullable.is_nullable = "YES".into();
    nullable.column_default = Some("guest".into());
    nullable.collation_name = Some("utf8mb4_0900_ai_ci".into());
    let mut generated = column("normalized_email", "varchar", "varchar(255)");
    generated.ordinal_position = 2;
    generated.extra = "STORED GENERATED on update CURRENT_TIMESTAMP".into();
    generated.generation_expression = "lower(email)".into();

    let table = normalize_table("user", vec![nullable, generated], vec![]).unwrap();

    assert!(table.columns[0].nullable);
    assert_eq!(table.columns[0].default, CatalogDefault::Value("guest".into()));
    assert!(table.columns[1].generated);
    assert_eq!(table.columns[1].default, CatalogDefault::NullOrAbsent);
    assert!(table.diagnostics.iter().any(|d| d.field == "normalized_email" && d.reason.contains("generation expression")));
    assert!(table.diagnostics.iter().any(|d| d.field == "normalized_email" && d.reason.contains("on update")));
    assert!(table.diagnostics.iter().any(|d| d.field == "normalized_email" && d.reason.contains("DEFAULT NULL")));
    assert!(table.diagnostics.iter().any(|d| d.field == "nickname" && d.reason.contains("collation")));
}

#[test]
fn reports_malformed_enum_and_rejects_invalid_nullable_metadata() {
    let mut malformed = column("state", "enum", "enum('ACTIVE','BROKEN)");
    let table = normalize_table("task", vec![malformed.clone()], vec![]).unwrap();
    assert!(matches!(table.columns[0].logical_type, LogicalType::Unsupported(_)));
    assert!(table.diagnostics.iter().any(|d| d.field == "state" && d.reason.contains("enum")));

    malformed.is_nullable = "MAYBE".into();
    let error = normalize_table("task", vec![malformed], vec![]).unwrap_err();
    assert!(error.to_string().contains("nullable"));
}

#[test]
fn rejects_duplicate_column_ordinals_and_indexes_that_reference_missing_columns() {
    let first = column("first", "int", "int");
    let mut second = column("second", "int", "int");
    second.ordinal_position = first.ordinal_position;
    assert!(normalize_table("sample", vec![first, second], vec![]).unwrap_err().to_string().contains("ordinal"));

    let table = normalize_table("sample", vec![column("present", "int", "int")], vec![IndexRow::column("idx_missing", 1, 1, "absent")]);
    assert!(table.unwrap_err().to_string().contains("absent"));
}

#[test]
fn rejects_indexes_with_inconsistent_unique_flags() {
    let mut left = column("left_id", "int", "int");
    left.ordinal_position = 1;
    let mut right = column("right_id", "int", "int");
    right.ordinal_position = 2;
    let error =
        normalize_table("sample", vec![left, right], vec![IndexRow::column("mixed", 0, 1, "left_id"), IndexRow::column("mixed", 1, 2, "right_id")])
            .unwrap_err();
    assert!(error.to_string().contains("non_unique"));
}

#[test]
fn reports_varchar_length_that_text_manifest_does_not_represent() {
    let table = normalize_table("sample", vec![column("label", "varchar", "varchar(80)")], vec![]).unwrap();
    assert!(matches!(table.columns[0].logical_type, LogicalType::Text));
    assert!(table.diagnostics.iter().any(|d| d.field == "label" && d.reason.contains("length")));
}

fn foreign_key(constraint_name: &str, ordinal_position: u64, column_name: &str, target: (&str, &str, &str), actions: (&str, &str)) -> ForeignKeyRow {
    let (referenced_schema, referenced_table, referenced_column) = target;
    let (delete_rule, update_rule) = actions;
    ForeignKeyRow {
        constraint_schema: "face".into(),
        table_name: "comment".into(),
        constraint_name: constraint_name.into(),
        ordinal_position,
        column_name: column_name.into(),
        referenced_table_schema: Some(referenced_schema.into()),
        referenced_table_name: Some(referenced_table.into()),
        referenced_column_name: Some(referenced_column.into()),
        delete_rule: Some(delete_rule.into()),
        update_rule: Some(update_rule.into()),
    }
}

#[test]
fn preserves_composite_foreign_key_order_targets_actions_and_constraint_identity() {
    let rows = vec![
        foreign_key("fk_pair", 2, "right_id", ("media", "pair_parent", "right_id"), ("CASCADE", "CASCADE")),
        foreign_key("fk_single", 1, "owner_id", ("accounts", "user", "id"), ("SET NULL", "NO ACTION")),
        foreign_key("fk_pair", 1, "left_id", ("media", "pair_parent", "left_id"), ("CASCADE", "CASCADE")),
    ];
    let keys = normalize_foreign_keys("face", "comment", &["left_id".into(), "right_id".into(), "owner_id".into()], rows).unwrap();
    assert_eq!(keys.len(), 2);
    let pair = keys.iter().find(|key| key.name == "fk_pair").unwrap();
    assert_eq!(pair.source_schema, "face");
    assert_eq!(pair.source_table, "comment");
    assert_eq!(pair.columns, ["left_id", "right_id"]);
    assert_eq!(pair.referenced_schema, "media");
    assert_eq!(pair.referenced_table, "pair_parent");
    assert_eq!(pair.referenced_columns, ["left_id", "right_id"]);
    assert_eq!(pair.on_delete.to_string(), "CASCADE");
    assert_eq!(pair.on_update.to_string(), "CASCADE");
    assert_eq!(serde_json::to_value(pair).unwrap()["on_delete"], "CASCADE");
    let single = keys.iter().find(|key| key.name == "fk_single").unwrap();
    assert_eq!(single.referenced_schema, "accounts");
    assert_eq!(single.on_delete.to_string(), "SET NULL");
    assert_eq!(single.on_update.to_string(), "NO ACTION");
}

#[test]
fn rejects_malformed_or_unsupported_foreign_key_metadata() {
    let columns = ["left_id".into(), "right_id".into()];
    let out_of_order = vec![
        foreign_key("fk_pair", 1, "left_id", ("face", "parent", "left_id"), ("CASCADE", "CASCADE")),
        foreign_key("fk_pair", 3, "right_id", ("face", "parent", "right_id"), ("CASCADE", "CASCADE")),
    ];
    assert!(normalize_foreign_keys("face", "comment", &columns, out_of_order).unwrap_err().to_string().contains("sequence"));

    let missing_column = foreign_key("fk_missing", 1, "absent", ("face", "parent", "id"), ("CASCADE", "CASCADE"));
    assert!(normalize_foreign_keys("face", "comment", &columns, vec![missing_column]).unwrap_err().to_string().contains("absent"));

    let unknown_action = vec![foreign_key("fk_unknown", 1, "left_id", ("face", "parent", "id"), ("MAGIC", "CASCADE"))];
    assert!(normalize_foreign_keys("face", "comment", &columns, unknown_action).unwrap_err().to_string().contains("unsupported delete rule"));

    let unsupported_action = vec![foreign_key("fk_default", 1, "left_id", ("face", "parent", "id"), ("SET DEFAULT", "CASCADE"))];
    assert!(normalize_foreign_keys("face", "comment", &columns, unsupported_action).unwrap_err().to_string().contains("SET DEFAULT"));

    let mut missing_target = foreign_key("fk_target", 1, "left_id", ("face", "parent", "id"), ("CASCADE", "CASCADE"));
    missing_target.referenced_table_schema = None;
    assert!(normalize_foreign_keys("face", "comment", &columns, vec![missing_target]).unwrap_err().to_string().contains("referenced"));

    let mut missing_action = foreign_key("fk_action", 1, "left_id", ("face", "parent", "id"), ("CASCADE", "CASCADE"));
    missing_action.delete_rule = None;
    assert!(normalize_foreign_keys("face", "comment", &columns, vec![missing_action]).unwrap_err().to_string().contains("unsupported delete rule"));

    let mut missing_target_column = foreign_key("fk_target_column", 1, "left_id", ("face", "parent", "id"), ("CASCADE", "CASCADE"));
    missing_target_column.referenced_column_name = None;
    assert!(normalize_foreign_keys("face", "comment", &columns, vec![missing_target_column]).unwrap_err().to_string().contains("referenced column"));
}

/// Independent catalog fixture: eleven calibration laboratory tables, raw
/// synthetic metadata rows and separately specified expected key matrices.
/// This normalizes catalog rows; no observed live MySQL source is claimed.
#[test]
fn ordinary_calibration_catalog_matches_independent_key_matrix() {
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    let tables: Value = serde_json::from_str(include_str!(
        "fixtures/ordinary_calibration_catalog_rows.json"
    ))
    .unwrap();
    let expected: Value = serde_json::from_str(include_str!(
        "fixtures/ordinary_calibration_catalog_expectations.json"
    ))
    .unwrap();
    let tables = tables.as_array().unwrap();
    assert_eq!(tables.len(), 11);
    assert_eq!(
        tables
            .iter()
            .map(|t| t["columns"].as_array().unwrap().len())
            .sum::<usize>(),
        81
    );
    assert_eq!(
        tables
            .iter()
            .map(|t| t["references"].as_array().unwrap().len())
            .sum::<usize>(),
        13
    );

    fn text(value: &Value) -> String {
        value.as_str().expect("literal fixture value").to_owned()
    }
    fn texts(value: &Value) -> Vec<String> {
        value.as_array().unwrap().iter().map(text).collect()
    }
    type Key = (String, String, Vec<String>, bool, bool);
    type Ref = (String, String, String, String, String, String, String);
    let mut planned_indexes = BTreeSet::<Key>::new();
    for (table, col) in expected["primary"].as_object().unwrap() {
        assert!(planned_indexes.insert((
            table.clone(),
            "PRIMARY".into(),
            vec![text(col)],
            true,
            true
        )));
    }
    assert_eq!(planned_indexes.len(), 11);
    for (group, unique) in [("unique_indexes", true), ("ordinary_indexes", false)] {
        for row in expected[group].as_array().unwrap() {
            assert!(planned_indexes.insert((
                text(&row[0]),
                text(&row[1]),
                texts(&row[2]),
                unique,
                false
            )));
        }
    }
    let planned_refs = expected["foreign_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                text(&r[0]),
                text(&r[1]),
                text(&r[2]),
                text(&r[3]),
                text(&r[4]),
                text(&r[5]),
                text(&r[6]),
            )
        })
        .collect::<BTreeSet<Ref>>();
    assert_eq!(planned_refs.len(), 13);
    assert_eq!(
        planned_refs
            .iter()
            .filter(|r| r.5 == "CASCADE" && r.6 == "CASCADE")
            .count(),
        12
    );
    assert_eq!(
        planned_refs
            .iter()
            .filter(|r| r.5 == "SET NULL" && r.6 == "CASCADE")
            .count(),
        1
    );

    // Run the complete shape in two independent namespaces; no cross-namespace
    // row or constraint identity is conflated during normalization.
    for schema in ["calibration_lab", "calibration_archive"] {
        let mut table_names = Vec::new();
        let mut columns_all = Vec::new();
        let mut indexes_all = Vec::new();
        let mut refs_all = Vec::new();
        let mut sequential = BTreeMap::new();
        let mut actual_indexes = BTreeSet::<Key>::new();
        let mut actual_refs = BTreeSet::<Ref>::new();
        for table in tables {
            let name = text(&table["table"]);
            table_names.push(name.clone());
            let source_columns = table["columns"].as_array().unwrap();
            let columns = source_columns
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let column_type = text(&v[1]);
                    let data_type = column_type.split(['(', ' ']).next().unwrap().to_owned();
                    let mut row = column(v[0].as_str().unwrap(), &data_type, &column_type);
                    row.ordinal_position = i as u64 + 1;
                    row.is_nullable = if v[2].as_bool().unwrap() { "YES" } else { "NO" }.into();
                    row.column_default = v[3].as_str().map(str::to_owned);
                    row
                })
                .collect::<Vec<_>>();
            let indexes = table["indexes"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|spec| {
                    let unique = spec[1].as_bool().unwrap();
                    spec[2]
                        .as_array()
                        .unwrap()
                        .iter()
                        .enumerate()
                        .map(move |(i, col)| {
                            IndexRow::column(
                                spec[0].as_str().unwrap(),
                                if unique { 0 } else { 1 },
                                i as u64 + 1,
                                col.as_str().unwrap(),
                            )
                        })
                })
                .collect::<Vec<_>>();
            let refs = table["references"]
                .as_array()
                .unwrap()
                .iter()
                .map(|spec| ForeignKeyRow {
                    constraint_schema: schema.into(),
                    table_name: name.clone(),
                    constraint_name: text(&spec[0]),
                    ordinal_position: 1,
                    column_name: text(&spec[1]),
                    referenced_table_schema: Some(schema.into()),
                    referenced_table_name: Some(text(&spec[2])),
                    referenced_column_name: Some(text(&spec[3])),
                    delete_rule: Some(text(&spec[4])),
                    update_rule: Some(text(&spec[5])),
                })
                .collect::<Vec<_>>();
            columns_all.extend(columns.iter().cloned().map(|column| SchemaColumnRow {
                table_name: name.clone(),
                column,
            }));
            indexes_all.extend(indexes.iter().cloned().map(|index| SchemaIndexRow {
                table_name: name.clone(),
                index,
            }));
            refs_all.extend(refs.iter().cloned());
            let colnames = columns
                .iter()
                .map(|col| col.name.clone())
                .collect::<Vec<_>>();
            // Input order is deliberately reversed; ordinal rules must recover
            // the declaration rather than depend on row return order.
            let manifest = normalize_table(
                &name,
                columns.iter().rev().cloned().collect(),
                indexes.iter().rev().cloned().collect(),
            )
            .unwrap();
            let fks = normalize_foreign_keys(
                schema,
                &name,
                &colnames,
                refs.iter().rev().cloned().collect(),
            )
            .unwrap();
            assert_eq!(manifest.name, name);
            assert_eq!(manifest.columns.len(), columns.len());
            for (actual, source) in manifest.columns.iter().zip(columns.iter()) {
                assert_eq!(actual.name, source.name);
                assert_eq!(actual.ordinal_position, source.ordinal_position);
                assert_eq!(actual.nullable, source.is_nullable == "YES");
                assert_eq!(
                    actual.default,
                    source
                        .column_default
                        .clone()
                        .map(CatalogDefault::Value)
                        .unwrap_or(CatalogDefault::NullOrAbsent)
                );
                if source.data_type == "varchar" {
                    assert_eq!(actual.logical_type, LogicalType::Text);
                    assert!(
                        manifest
                            .diagnostics
                            .iter()
                            .any(|d| d.field == actual.name && d.reason.contains("length"))
                    );
                }
            }
            for index in &manifest.indexes {
                assert!(actual_indexes.insert((
                    name.clone(),
                    index.name.clone(),
                    index.columns.clone(),
                    index.unique,
                    index.primary
                )));
            }
            for fk in &fks {
                assert_eq!(fk.source_schema, schema);
                assert_eq!(fk.source_table, name);
                assert_eq!(fk.referenced_schema, schema);
                assert_eq!(fk.columns.len(), 1);
                assert_eq!(fk.referenced_columns.len(), 1);
                assert!(actual_refs.insert((
                    name.clone(),
                    fk.name.clone(),
                    fk.columns[0].clone(),
                    fk.referenced_table.clone(),
                    fk.referenced_columns[0].clone(),
                    fk.on_delete.to_string(),
                    fk.on_update.to_string()
                )));
            }
            assert!(sequential.insert(name, (manifest, fks)).is_none());
        }
        assert_eq!(actual_indexes, planned_indexes);
        assert_eq!(actual_refs, planned_refs);
        // The independent raw catalog must also describe actual reference
        // destinations, not just internally consistent string metadata.
        for (manifest, fks) in sequential.values() {
            for fk in fks {
                let (target, _) = &sequential[&fk.referenced_table];
                let source_column = manifest.columns.iter().find(|col| col.name == fk.columns[0]).unwrap();
                let target_column = target.columns.iter().find(|col| col.name == fk.referenced_columns[0]).unwrap();
                assert_eq!(source_column.logical_type, target_column.logical_type);
                assert!(target.indexes.iter().any(|index| index.unique && index.columns == fk.referenced_columns));
                if fk.on_delete.to_string() == "SET NULL" { assert!(source_column.nullable); }
            }
        }
        let shared = &sequential["instrument_state"];
        assert_eq!(
            shared.0.indexes.iter().find(|i| i.primary).unwrap().columns,
            ["serial"]
        );
        assert_eq!(shared.1[0].columns, ["serial"]);
        assert_eq!(shared.1[0].referenced_table, "instrument");
        let getcol = |table: &str, name: &str| {
            sequential[table]
                .0
                .columns
                .iter()
                .find(|c| c.name == name)
                .unwrap()
        };
        assert_eq!(
            getcol("laboratory", "zone").logical_type,
            LogicalType::Enum(vec!["LOCAL".into(), "REGIONAL".into(), "EXTERNAL".into()])
        );
        assert!(matches!(
            getcol("laboratory", "lab_no").logical_type,
            LogicalType::Integer {
                bits: 64,
                unsigned: true,
                ..
            }
        ));
        assert!(matches!(
            getcol("instrument", "withdrawn").logical_type,
            LogicalType::Integer {
                bits: 8,
                boolean_alias: true,
                ..
            }
        ));
        assert!(
            matches!(getcol("instrument","configuration").logical_type, LogicalType::Unsupported(ref ty) if ty=="json")
        );
        assert!(
            matches!(getcol("instrument","commissioned").logical_type, LogicalType::Unsupported(ref ty) if ty=="datetime")
        );
        assert!(
            sequential["instrument"]
                .0
                .diagnostics
                .iter()
                .any(|d| d.field == "configuration")
        );

        table_names.reverse();
        columns_all.reverse();
        indexes_all.reverse();
        refs_all.reverse();
        let wide = introspect_schema_from_schema_rows(
            schema,
            table_names,
            columns_all,
            indexes_all,
            refs_all,
        )
        .unwrap();
        assert_eq!(sequential, wide);
        assert_eq!(
            serde_json::to_vec(&sequential).unwrap(),
            serde_json::to_vec(&wide).unwrap()
        );
    }
}

use aip_migrate::mysql_catalog::{
    CatalogError, MysqlCatalogReader, MysqlDriverConfig, SQL_COLUMNS, SQL_COLUMNS_BY_SCHEMA, SQL_FOREIGN_KEYS, SQL_FOREIGN_KEYS_BY_SCHEMA,
    SQL_STATISTICS, SQL_STATISTICS_BY_SCHEMA, SQL_STATISTICS_MARIADB, SQL_STATISTICS_MARIADB_BY_SCHEMA, SQL_TABLES, SchemaColumnRow, SchemaIndexRow,
    introspect_schema, introspect_schema_from_schema_rows, introspect_table, normalize_mysql_error_code,
};

struct MockCatalogReader;

impl MysqlCatalogReader for MockCatalogReader {
    fn fetch_tables(&self, _schema: &str) -> impl std::future::Future<Output = Result<Vec<String>, CatalogError>> + Send {
        std::future::ready(Ok(vec!["users".into(), "comments".into()]))
    }

    fn fetch_columns(&self, _schema: &str, table: &str) -> impl std::future::Future<Output = Result<Vec<ColumnRow>, CatalogError>> + Send {
        let cols = match table {
            "users" => vec![
                ColumnRow {
                    name: "id".into(),
                    ordinal_position: 1,
                    data_type: "bigint".into(),
                    column_type: "bigint unsigned".into(),
                    is_nullable: "NO".into(),
                    column_default: None,
                    extra: "auto_increment".into(),
                    generation_expression: String::new(),
                    collation_name: None,
                },
                ColumnRow {
                    name: "email".into(),
                    ordinal_position: 2,
                    data_type: "varchar".into(),
                    column_type: "varchar(255)".into(),
                    is_nullable: "NO".into(),
                    column_default: None,
                    extra: String::new(),
                    generation_expression: String::new(),
                    collation_name: Some("utf8mb4_0900_ai_ci".into()),
                },
            ],
            "comments" => vec![
                ColumnRow {
                    name: "id".into(),
                    ordinal_position: 1,
                    data_type: "bigint".into(),
                    column_type: "bigint unsigned".into(),
                    is_nullable: "NO".into(),
                    column_default: None,
                    extra: "auto_increment".into(),
                    generation_expression: String::new(),
                    collation_name: None,
                },
                ColumnRow {
                    name: "user_id".into(),
                    ordinal_position: 2,
                    data_type: "bigint".into(),
                    column_type: "bigint unsigned".into(),
                    is_nullable: "NO".into(),
                    column_default: None,
                    extra: String::new(),
                    generation_expression: String::new(),
                    collation_name: None,
                },
            ],
            _ => vec![],
        };
        std::future::ready(Ok(cols))
    }

    fn fetch_indexes(&self, _schema: &str, _table: &str) -> impl std::future::Future<Output = Result<Vec<IndexRow>, CatalogError>> + Send {
        std::future::ready(Ok(vec![IndexRow::column("PRIMARY", 0, 1, "id")]))
    }

    fn fetch_foreign_keys(&self, _schema: &str, table: &str) -> impl std::future::Future<Output = Result<Vec<ForeignKeyRow>, CatalogError>> + Send {
        let fks = if table == "comments" {
            vec![ForeignKeyRow {
                constraint_schema: "app_db".into(),
                table_name: "comments".into(),
                constraint_name: "fk_comments_user".into(),
                ordinal_position: 1,
                column_name: "user_id".into(),
                referenced_table_schema: Some("app_db".into()),
                referenced_table_name: Some("users".into()),
                referenced_column_name: Some("id".into()),
                delete_rule: Some("CASCADE".into()),
                update_rule: Some("CASCADE".into()),
            }]
        } else {
            vec![]
        };
        std::future::ready(Ok(fks))
    }
}

#[tokio::test]
async fn mysql_catalog_reader_introspect_pipeline_and_sql_constants() {
    assert!(SQL_TABLES.contains("INFORMATION_SCHEMA.TABLES"));
    assert!(SQL_COLUMNS.contains("INFORMATION_SCHEMA.COLUMNS"));
    assert!(SQL_COLUMNS.contains("COALESCE(GENERATION_EXPRESSION, '')"));
    assert!(SQL_STATISTICS.contains("INFORMATION_SCHEMA.STATISTICS"));
    assert!(SQL_STATISTICS_MARIADB.contains("NULL AS EXPRESSION"));
    assert!(SQL_FOREIGN_KEYS.contains("INFORMATION_SCHEMA.KEY_COLUMN_USAGE"));
    assert!(SQL_FOREIGN_KEYS.contains("INFORMATION_SCHEMA.REFERENTIAL_CONSTRAINTS"));

    let reader = MockCatalogReader;
    let (table_manifest, fks) = introspect_table(&reader, "app_db", "comments").await.unwrap();
    assert_eq!(table_manifest.name, "comments");
    assert_eq!(table_manifest.columns.len(), 2);
    assert_eq!(table_manifest.indexes.len(), 1);
    assert_eq!(fks.len(), 1);
    assert_eq!(fks[0].referenced_table, "users");

    let full_schema = introspect_schema(&reader, "app_db").await.unwrap();
    assert_eq!(full_schema.len(), 2);
    assert!(full_schema.contains_key("users"));
    assert!(full_schema.contains_key("comments"));
}

#[tokio::test]
async fn schema_wide_introspect_produces_identical_catalog_to_sequential_introspect() {
    assert!(SQL_COLUMNS_BY_SCHEMA.contains("WHERE c.TABLE_SCHEMA = ?"));
    assert!(SQL_COLUMNS_BY_SCHEMA.contains("ORDER BY c.TABLE_NAME ASC, c.ORDINAL_POSITION ASC"));
    // INFORMATION_SCHEMA.COLUMNS also lists view columns; the schema-wide read must stay on base tables.
    assert!(SQL_COLUMNS_BY_SCHEMA.contains("t.TABLE_TYPE = 'BASE TABLE'"));
    assert!(SQL_STATISTICS_BY_SCHEMA.contains("ORDER BY TABLE_NAME ASC, INDEX_NAME ASC, SEQ_IN_INDEX ASC"));
    assert!(SQL_STATISTICS_MARIADB_BY_SCHEMA.contains("NULL AS EXPRESSION"));
    assert!(SQL_FOREIGN_KEYS_BY_SCHEMA.contains("WHERE k.CONSTRAINT_SCHEMA = ? AND k.REFERENCED_TABLE_NAME IS NOT NULL"));

    let reader = MockCatalogReader;
    let sequential = introspect_schema(&reader, "app_db").await.unwrap();

    let tables = reader.fetch_tables("app_db").await.unwrap();
    let mut columns = Vec::new();
    let mut indexes = Vec::new();
    let mut foreign_keys = Vec::new();

    for table in &tables {
        for col in reader.fetch_columns("app_db", table).await.unwrap() {
            columns.push(SchemaColumnRow { table_name: table.clone(), column: col });
        }
        for idx in reader.fetch_indexes("app_db", table).await.unwrap() {
            indexes.push(SchemaIndexRow { table_name: table.clone(), index: idx });
        }
        for fk in reader.fetch_foreign_keys("app_db", table).await.unwrap() {
            foreign_keys.push(fk);
        }
    }

    let schema_wide = introspect_schema_from_schema_rows("app_db", tables, columns, indexes, foreign_keys).unwrap();

    let seq_json = serde_json::to_string(&sequential).unwrap();
    let wide_json = serde_json::to_string(&schema_wide).unwrap();
    assert_eq!(seq_json, wide_json, "schema-wide introspect output must match sequential introspect byte-for-byte");
    assert_eq!(
        spike_v1_fixture::digest(&serde_json::to_value(&sequential).unwrap()),
        spike_v1_fixture::digest(&serde_json::to_value(&schema_wide).unwrap())
    );
}

#[test]
fn mysql_driver_config_url_parsing_and_secret_redaction() {
    let url = "mysql://db_admin:super_secret_pass@10.0.0.5:3306/facereview_prod?sslmode=required";
    let cfg = MysqlDriverConfig::parse_url(url).expect("valid mysql url should parse");
    assert_eq!(cfg.host, "10.0.0.5");
    assert_eq!(cfg.port, 3306);
    assert_eq!(cfg.user, "db_admin");
    assert_eq!(cfg.database, "facereview_prod");
    assert_eq!(cfg.password.as_deref(), Some("super_secret_pass"));
    assert!(cfg.tls_required, "sslmode=required must set tls_required to true");

    let sanitized = cfg.display_sanitized();
    assert!(!sanitized.contains("super_secret_pass"), "secret password must never appear in display_sanitized");
    assert!(sanitized.contains("db_admin:***@10.0.0.5:3306/facereview_prod"));

    // Debug output must NOT leak raw password
    let debug_repr = format!("{cfg:?}");
    assert!(!debug_repr.contains("super_secret_pass"), "Debug output must not leak raw password");
    assert!(debug_repr.contains("***"), "Debug output must mask password");

    // Percent-encoded password decode (%40 -> @)
    let encoded_url = "mysql://verifier:p%40ss@db.example:3306/facereview";
    let enc_cfg = MysqlDriverConfig::parse_url(encoded_url).expect("percent-encoded url should parse");
    assert_eq!(enc_cfg.password.as_deref(), Some("p@ss"), "percent-encoded password must be decoded");

    // IPv6 host address support
    let ipv6_url = "mysql://verifier:pw@[2001:db8::1]:3306/facereview";
    let ip6_cfg = MysqlDriverConfig::parse_url(ipv6_url).expect("IPv6 host url should parse");
    assert_eq!(ip6_cfg.host, "[2001:db8::1]");
    assert_eq!(ip6_cfg.port, 3306);
    assert_eq!(ip6_cfg.database, "facereview");

    // MariaDB scheme
    let maria_url = "mariadb://app:another_secret@localhost/my_db";
    let mcfg = MysqlDriverConfig::parse_url(maria_url).expect("mariadb url should parse");
    assert_eq!(mcfg.user, "app");
    assert_eq!(mcfg.port, 3306);
    assert_eq!(mcfg.database, "my_db");
    assert!(!mcfg.display_sanitized().contains("another_secret"));

    // Invalid scheme
    let pg_url = "postgres://user:pass@localhost:5432/db";
    assert!(MysqlDriverConfig::parse_url(pg_url).is_err());
}

#[test]
fn mysql_error_code_normalization_and_secret_freedom() {
    let err_auth = normalize_mysql_error_code(1045, "Access denied for user 'admin'@'localhost' (using password: YES)");
    assert_eq!(err_auth.code, "DB_AUTH_FAILED");
    assert!(!err_auth.message.contains("admin"), "credentials must be sanitized from error message");

    let err_dup = normalize_mysql_error_code(1062, "Duplicate entry 'test@example.com' for key 'users.email'");
    assert_eq!(err_dup.code, "UNIQUE_VIOLATION");

    let err_deadlock = normalize_mysql_error_code(1213, "Deadlock found when trying to get lock; try restarting transaction");
    assert_eq!(err_deadlock.code, "DEADLOCK_DETECTED");

    let err_timeout = normalize_mysql_error_code(1205, "Lock wait timeout exceeded; try restarting transaction");
    assert_eq!(err_timeout.code, "LOCK_TIMEOUT");

    let err_fk = normalize_mysql_error_code(1451, "Cannot delete or update a parent row: a foreign key constraint fails");
    assert_eq!(err_fk.code, "FOREIGN_KEY_VIOLATION");

    let err_conn = normalize_mysql_error_code(2003, "Can't connect to MySQL server on '127.0.0.1'");
    assert_eq!(err_conn.code, "DB_CONNECT_FAILED");

    // Error 1105 with embedded raw URL containing secret credentials must be sanitized
    let err_generic = normalize_mysql_error_code(1105, "unknown server error: mysql://verifier:synthetic_secret@db.example:3306/facereview");
    assert_eq!(err_generic.code, "DB_ERROR");
    assert!(!err_generic.message.contains("synthetic_secret"), "embedded password in error message must be sanitized");
    assert!(err_generic.message.contains("verifier:***@db.example:3306/facereview"));

    let err_multiple = normalize_mysql_error_code(1105, "first mysql://verifier:first_secret@a/db then mysql://verifier:second_secret@b/db");
    assert!(!err_multiple.message.contains("first_secret"));
    assert!(!err_multiple.message.contains("second_secret"));
    assert!(err_multiple.message.contains("mysql://verifier:***@a/db"));
    assert!(err_multiple.message.contains("mysql://verifier:***@b/db"));
}

#[tokio::test]
async fn external_introspect_rejects_mysql_url_without_leaking_secrets() {
    let raw_url = "mysql://admin:super_secret_db_password@127.0.0.1:3306/facereview";
    let err = aip_migrate::external::introspect(raw_url, "facereview").await.unwrap_err();
    #[cfg(not(feature = "mysql"))]
    assert_eq!(err["code"], "DB_ADAPTER_UNSUPPORTED");
    #[cfg(feature = "mysql")]
    assert_eq!(err["code"], "DB_INTROSPECT");
    assert!(!err.to_string().contains("super_secret_db_password"), "secret must never leak in introspect error");
}

#[test]
fn percent_decode_handles_malformed_and_edge_case_inputs() {
    use aip_migrate::mysql_catalog::percent_decode;

    // Standard valid decoding
    assert_eq!(percent_decode("p%40ss"), "p@ss");
    assert_eq!(percent_decode("hello%20world"), "hello world");

    // Invalid hex sequence preserved without panic
    assert_eq!(percent_decode("foo%ZZbar"), "foo%ZZbar");
    assert_eq!(percent_decode("val%4Gtest"), "val%4Gtest");

    // Incomplete percent at string boundaries
    assert_eq!(percent_decode("trailing%"), "trailing%");
    assert_eq!(percent_decode("trailing%4"), "trailing%4");

    // Empty string
    assert_eq!(percent_decode(""), "");

    // Pure unencoded string
    assert_eq!(percent_decode("normal_string_123"), "normal_string_123");
}

#[test]
fn mysql_driver_config_parses_various_url_configurations_safely() {
    // 1. IPv6 without explicit port defaults to 3306
    let ip6_url = "mysql://u:p@[2001:db8::1]/app_db";
    let cfg1 = MysqlDriverConfig::parse_url(ip6_url).unwrap();
    assert_eq!(cfg1.host, "[2001:db8::1]");
    assert_eq!(cfg1.port, 3306);
    assert_eq!(cfg1.database, "app_db");

    // 2. User without password
    let no_pass_url = "mysql://developer@db.internal:3306/analytics";
    let cfg2 = MysqlDriverConfig::parse_url(no_pass_url).unwrap();
    assert_eq!(cfg2.user, "developer");
    assert_eq!(cfg2.password, None);
    assert_eq!(cfg2.display_sanitized(), "mysql://developer@db.internal:3306/analytics");

    // 3. SSL modes
    let ssl_req = "mysql://app:pw@10.0.0.1:3306/db?sslmode=required";
    assert!(MysqlDriverConfig::parse_url(ssl_req).unwrap().tls_required);

    let ssl_dis = "mysql://app:pw@127.0.0.1:3306/db?sslmode=disabled";
    assert!(!MysqlDriverConfig::parse_url(ssl_dis).unwrap().tls_required);

    let ssl_full = "mysql://app:pw@10.0.0.1:3306/db?ssl-mode=verify-full";
    assert!(MysqlDriverConfig::parse_url(ssl_full).unwrap().tls_required);
}

#[test]
fn mysql_driver_config_requires_verified_tls_for_remote_hosts_and_rejects_bad_modes() {
    assert!(MysqlDriverConfig::parse_url("mysql://app:pw@db.example/app").unwrap().tls_required);
    assert!(!MysqlDriverConfig::parse_url("mysql://app:pw@127.0.0.1/app").unwrap().tls_required);
    assert!(MysqlDriverConfig::parse_url("mysql://app:pw@db.example/app?sslmode=disabled").is_err());
    assert!(MysqlDriverConfig::parse_url("mysql://app:pw@db.example/app?sslmode=typo").is_err());
    assert!(MysqlDriverConfig::parse_url("mysql://app:pw@db.example/app?sslmode").is_err());
    assert!(MysqlDriverConfig::parse_url("mysql://app:pw@db.example/app?sslmode=&ssl-mode=require").is_err());
    assert!(MysqlDriverConfig::parse_url("mysql://app:pw@localhost/app?sslmode=prefer").is_err());
}

#[test]
#[cfg(any())]
fn mysql_wire_protocol_packet_framing_and_response_integration() {
    use aip_migrate::mysql_wire::{CommandPacket, PacketHeader, RawPacket, ServerResponse};

    // Verify command query serialization
    let cmd = CommandPacket::query(SQL_TABLES);
    let serialized = cmd.serialize();
    let header = PacketHeader::decode(&serialized[..4]).unwrap();
    assert_eq!(header.payload_length as usize, cmd.payload.len());
    assert_eq!(header.sequence_id, 0);

    // Verify OK response parsing
    let ok_packet = RawPacket::new(1, vec![0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00]);
    let resp = ServerResponse::parse(&ok_packet).unwrap();
    match resp {
        ServerResponse::Ok { affected_rows, .. } => assert_eq!(affected_rows, 0),
        _ => panic!("expected OK response"),
    }
}

/// The catalog fingerprint is the SHA-256 of this manifest as JSON. A column type serde cannot serialize (enum members,
/// DATETIME, DECIMAL, ...) used to make every fingerprint, adoption and fenced request fail for any schema that has one.
#[test]
fn every_logical_type_serializes_so_the_catalog_fingerprint_is_computable() {
    let mut id = column("id", "bigint", "bigint");
    id.ordinal_position = 1;
    let mut kind = column("kind", "enum", "enum('MEMO','TODO')");
    kind.ordinal_position = 2;
    let mut created = column("created", "datetime", "datetime(6)");
    created.ordinal_position = 3;
    let mut score = column("score", "decimal", "decimal(10,2)");
    score.ordinal_position = 4;
    let table = normalize_table("note", vec![id, kind, created, score], vec![IndexRow::column("PRIMARY", 0, 1, "id")]).expect("normalizes");
    let value = serde_json::to_value(&table).expect("manifest with enum and unsupported types must serialize");
    let again: aip_migrate::mysql_catalog::TableManifest = serde_json::from_value(value.clone()).expect("and round-trip");
    assert_eq!(again, table);
    // The precision and scale are part of the fingerprint input, so changing them is observable drift.
    let mut widened = column("created", "datetime", "datetime(3)");
    widened.ordinal_position = 3;
    let mut id = column("id", "bigint", "bigint");
    id.ordinal_position = 1;
    let mut kind = column("kind", "enum", "enum('MEMO','TODO')");
    kind.ordinal_position = 2;
    let mut score = column("score", "decimal", "decimal(10,2)");
    score.ordinal_position = 4;
    let other = normalize_table("note", vec![id, kind, widened, score], vec![IndexRow::column("PRIMARY", 0, 1, "id")]).unwrap();
    assert_ne!(serde_json::to_value(&other).unwrap(), value, "datetime(6) vs datetime(3) must differ");
}
