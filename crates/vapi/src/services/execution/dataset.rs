//! Bounded, count-only queries over a server-owned dataset descriptor.
//!
//! Requests name fields by their public descriptor names. Only this module
//! maps them to warehouse columns, and every value is a bound parameter.
use std::collections::BTreeSet;

use serde::Deserialize;
use tonic::Status;

use crate::proto::{
    DatasetDescriptor, DatasetField, DatasetFilter, DatasetGroup, DatasetGroupKey, DatasetSnapshot,
    NormalizedDatasetQuery, QueryDatasetRequest,
};

pub(super) const MAX_GROUP_FIELDS: usize = 2;
pub(super) const MAX_LIMIT: u32 = 25;
const DEFAULT_LIMIT: u32 = 10;
const MAX_VALUE_BYTES: usize = 64;
const ORDER: &str = "row_count desc, then group values asc (absent values last)";

pub(super) struct FieldSpec {
    pub name: &'static str,
    pub kind: &'static str,
    /// Warehouse column. Never shown to callers.
    pub column: &'static str,
    pub description: &'static str,
    pub accepts: fn(&str) -> bool,
}

pub(super) struct DatasetSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub row_description: &'static str,
    /// Warehouse relation holding only committed rows.
    pub relation: &'static str,
    /// Selects one snapshot. Its parameters are bound by the caller.
    pub snapshot_predicate: &'static str,
    pub fields: &'static [FieldSpec],
}

impl DatasetSpec {
    pub(super) fn descriptor(&self, snapshot: DatasetSnapshot) -> DatasetDescriptor {
        DatasetDescriptor {
            dataset_id: self.id.into(),
            title: self.title.into(),
            description: self.description.into(),
            snapshot: Some(snapshot),
            fields: self
                .fields
                .iter()
                .map(|field| DatasetField {
                    name: field.name.into(),
                    r#type: field.kind.into(),
                    description: field.description.into(),
                })
                .collect(),
            row_description: self.row_description.into(),
        }
    }

    fn field(&self, name: &str) -> Result<&FieldSpec, Status> {
        self.fields.iter().find(|field| field.name == name).ok_or_else(|| {
            let known: Vec<_> = self.fields.iter().map(|field| field.name).collect();
            Status::invalid_argument(format!(
                "Unknown field '{}' for dataset {}. Known fields: {}",
                name.chars().take(64).collect::<String>(),
                self.id,
                known.join(", ")
            ))
        })
    }
}

/// A validated query: the statement, its bound values and its normal form.
pub(super) struct Plan {
    pub sql: String,
    pub params: Vec<(String, String)>,
    pub query: NormalizedDatasetQuery,
}

pub(super) fn plan(spec: &DatasetSpec, request: &QueryDatasetRequest) -> Result<Plan, Status> {
    if request.limit > MAX_LIMIT {
        return Err(Status::invalid_argument(format!("limit must be 0–{MAX_LIMIT}")));
    }
    let limit = if request.limit == 0 { DEFAULT_LIMIT } else { request.limit };
    if request.group_by.len() > MAX_GROUP_FIELDS {
        return Err(Status::invalid_argument(format!(
            "Group by at most {MAX_GROUP_FIELDS} fields"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut groups = Vec::new();
    for name in &request.group_by {
        let field = spec.field(name)?;
        if !seen.insert(field.name) {
            return Err(Status::invalid_argument(format!("Field '{}' is grouped twice", field.name)));
        }
        groups.push(field);
    }
    let mut filters = Vec::new();
    let mut seen = BTreeSet::new();
    for filter in &request.filters {
        let field = spec.field(&filter.field)?;
        if !seen.insert(field.name) {
            return Err(Status::invalid_argument(format!(
                "Field '{}' is filtered twice",
                field.name
            )));
        }
        if filter.value.len() > MAX_VALUE_BYTES || !(field.accepts)(&filter.value) {
            return Err(Status::invalid_argument(format!(
                "Invalid value for '{}': {}",
                field.name, field.description
            )));
        }
        filters.push((field, filter.value.clone()));
    }
    filters.sort_by_key(|(field, _)| field.name);

    let mut params = Vec::new();
    let mut predicate = spec.snapshot_predicate.to_owned();
    for (index, (field, value)) in filters.iter().enumerate() {
        predicate.push_str(&format!(" AND {} = {{f{index}:String}}", field.column));
        params.push((format!("param_f{index}"), value.clone()));
    }
    params.push(("param_limit".into(), limit.to_string()));
    let sql = if groups.is_empty() {
        format!(
            "SELECT count() AS row_count, row_count AS matched_rows, toUInt64(1) AS group_count \
             FROM {} WHERE {predicate} FORMAT JSONEachRow",
            spec.relation
        )
    } else {
        let keys: Vec<_> = groups
            .iter()
            .enumerate()
            .map(|(index, field)| format!("{} AS g{index}", field.column))
            .collect();
        let names: Vec<_> = (0..groups.len()).map(|index| format!("g{index}")).collect();
        let order: Vec<_> = names.iter().map(|name| format!("{name} ASC NULLS LAST")).collect();
        format!(
            "SELECT {}, count() AS row_count, sum(count()) OVER () AS matched_rows, \
             count() OVER () AS group_count FROM {} WHERE {predicate} GROUP BY {} \
             ORDER BY row_count DESC, {} LIMIT {{limit:UInt32}} FORMAT JSONEachRow",
            keys.join(", "),
            spec.relation,
            names.join(", "),
            order.join(", ")
        )
    };
    Ok(Plan {
        sql,
        params,
        query: NormalizedDatasetQuery {
            dataset_id: spec.id.into(),
            filters: filters
                .into_iter()
                .map(|(field, value)| DatasetFilter { field: field.name.into(), value })
                .collect(),
            group_by: groups.iter().map(|field| field.name.into()).collect(),
            order: ORDER.into(),
            limit,
        },
    })
}

#[derive(Deserialize)]
pub(super) struct Row {
    g0: Option<String>,
    g1: Option<String>,
    row_count: u64,
    matched_rows: u64,
    group_count: u64,
}

/// Groups, matched rows and distinct group count from the planned query.
pub(super) fn groups(query: &NormalizedDatasetQuery, rows: Vec<Row>) -> (Vec<DatasetGroup>, u64, u64) {
    let matched = rows.first().map_or(0, |row| row.matched_rows);
    let count = rows.first().map_or(0, |row| row.group_count);
    let groups = rows
        .into_iter()
        .map(|row| DatasetGroup {
            keys: query
                .group_by
                .iter()
                .zip([row.g0, row.g1])
                .map(|(field, value)| DatasetGroupKey { field: field.clone(), value, ..Default::default() })
                .collect(),
            row_count: row.row_count,
        })
        .collect();
    (groups, matched, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: DatasetSpec = DatasetSpec {
        id: "test.rows",
        title: "",
        description: "",
        row_description: "",
        relation: "t",
        snapshot_predicate: "snap = {snapshot:String}",
        fields: &[
            FieldSpec { name: "owner", kind: "string", column: "owner_col", description: "", accepts: |v| !v.is_empty() },
            FieldSpec { name: "tag", kind: "string", column: "tag_col", description: "", accepts: |v| v.bytes().all(|b| b.is_ascii_digit()) },
        ],
    };

    fn request(filters: &[(&str, &str)], group_by: &[&str], limit: u32) -> QueryDatasetRequest {
        QueryDatasetRequest {
            dataset_id: SPEC.id.into(),
            filters: filters
                .iter()
                .map(|(field, value)| DatasetFilter { field: (*field).into(), value: (*value).into() })
                .collect(),
            group_by: group_by.iter().map(|name| (*name).into()).collect(),
            limit,
            ..Default::default()
        }
    }

    #[test]
    fn maps_public_fields_to_columns_and_binds_every_value() {
        let plan = plan(&SPEC, &request(&[("tag", "7"), ("owner", "x' OR 1=1")], &["tag"], 0)).unwrap();
        assert!(plan.sql.contains("owner_col = {f0:String} AND tag_col = {f1:String}"));
        assert!(plan.sql.contains("tag_col AS g0") && plan.sql.contains("LIMIT {limit:UInt32}"));
        assert!(!plan.sql.contains("x'"));
        assert_eq!(plan.params[0], ("param_f0".into(), "x' OR 1=1".into()));
        assert_eq!(plan.query.limit, DEFAULT_LIMIT);
        assert_eq!(plan.query.filters.iter().map(|f| f.field.as_str()).collect::<Vec<_>>(), ["owner", "tag"]);
    }

    #[test]
    fn rejects_unknown_columns_duplicates_bad_values_and_unbounded_requests() {
        let code = |r: QueryDatasetRequest| plan(&SPEC, &r).err().map(|s| s.code());
        let invalid = Some(tonic::Code::InvalidArgument);
        assert_eq!(code(request(&[], &["owner_col"], 1)), invalid);
        assert_eq!(code(request(&[("nope", "1")], &[], 1)), invalid);
        assert_eq!(code(request(&[], &["tag", "tag"], 1)), invalid);
        assert_eq!(code(request(&[("tag", "1"), ("tag", "2")], &[], 1)), invalid);
        assert_eq!(code(request(&[("tag", "abc")], &[], 1)), invalid);
        assert_eq!(code(request(&[], &["tag", "owner", "tag"], 1)), invalid);
        assert_eq!(code(request(&[], &[], MAX_LIMIT + 1)), invalid);
        assert!(plan(&SPEC, &request(&[], &[], 0)).unwrap().sql.starts_with("SELECT count()"));
    }
}
