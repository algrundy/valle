use crate::gumption::lower::{ClickHouseParam, ClickHouseType, ClickHouseValue};

#[derive(Debug, Clone)]
pub struct EntityRefColumn {
    pub sql: String,
    pub nullable: bool,
}

#[derive(Debug, Clone)]
pub struct QueryParts {
    pub from: String,
    pub where_clauses: Vec<String>,
    pub group_by: Vec<String>,
    pub order_by: Vec<String>,
    pub limit: Option<u64>,
    pub params: Vec<ClickHouseParam>,
    pub next_param: usize,
}

impl QueryParts {
    pub fn new(from: String) -> Self {
        Self {
            from,
            where_clauses: Vec::new(),
            group_by: Vec::new(),
            order_by: Vec::new(),
            limit: None,
            params: Vec::new(),
            next_param: 0,
        }
    }

    pub fn bind_string(&mut self, value: String) -> String {
        self.bind(ClickHouseType::String, ClickHouseValue::String(value))
    }

    pub fn bind_float64(&mut self, value: f64) -> String {
        self.bind(ClickHouseType::Float64, ClickHouseValue::Float64(value))
    }

    pub fn bind_bool(&mut self, value: bool) -> String {
        self.bind(
            ClickHouseType::UInt8,
            ClickHouseValue::UInt8(if value { 1 } else { 0 }),
        )
    }

    pub fn bind(&mut self, clickhouse_type: ClickHouseType, value: ClickHouseValue) -> String {
        let name = format!("p{}", self.next_param);
        self.next_param += 1;
        let placeholder = format!("{{{}:{}}}", name, clickhouse_type.as_clickhouse());
        self.params.push(ClickHouseParam {
            name,
            clickhouse_type,
            value,
        });
        placeholder
    }

    pub fn where_sql(&self) -> String {
        if self.where_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", self.where_clauses.join("\n  AND "))
        }
    }

    pub fn finish(&self, select: String) -> String {
        let mut sql = format!("SELECT {select}\nFROM {}", self.from);

        if !self.where_clauses.is_empty() {
            sql.push_str("\nWHERE ");
            sql.push_str(&self.where_clauses.join("\n  AND "));
        }

        if !self.group_by.is_empty() {
            sql.push_str("\nGROUP BY ");
            sql.push_str(&self.group_by.join(", "));
        }

        if !self.order_by.is_empty() {
            sql.push_str("\nORDER BY ");
            sql.push_str(&self.order_by.join(", "));
        }

        if let Some(limit) = self.limit {
            sql.push_str("\nLIMIT ");
            sql.push_str(&limit.to_string());
        }

        sql
    }
}
