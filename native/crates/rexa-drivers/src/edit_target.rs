//! Which table an ad-hoc `SELECT` reads, so the SQL editor's results grid
//! can write inline edits back (`UPDATE … WHERE pk = …`).
//!
//! Only plain single-table selects qualify: one `SELECT` (no CTE, set
//! operation, join, subquery source, `DISTINCT`, `GROUP BY` or `HAVING`)
//! whose projection is `*`, `t.*` or bare column references. Anything
//! computed maps to [`ProjItem::Other`] and stays read-only.

use crate::Kind;
use sqlparser::ast::{
    Expr, GroupByExpr, ObjectName, ObjectNamePart, SelectItem, SelectItemQualifiedWildcardKind, SetExpr, Statement,
    TableFactor,
};
use sqlparser::dialect::{Dialect as SqlDialect, GenericDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::parser::Parser;

/// One projection item of the select list.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjItem {
    /// `*` / `t.*`: expands to the table's columns, by result column name.
    Wildcard,
    /// A bare column reference (`col`, `t.col`, `col AS x`); the source column name.
    Column(String),
    /// Anything else (expressions, literals, function calls).
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditTarget {
    pub schema: Option<String>,
    pub table: String,
    pub items: Vec<ProjItem>,
}

impl EditTarget {
    /// Source column (as written in the SQL) for each of `result_columns`
    /// (`None` = not a plain table column). Positional when the projection
    /// has at most one wildcard; `None` when the shapes don't line up.
    pub fn map_columns(&self, result_columns: &[String]) -> Option<Vec<Option<String>>> {
        let wildcards = self.items.iter().filter(|i| **i == ProjItem::Wildcard).count();
        let fixed = self.items.len() - wildcards;
        let expanded = match wildcards {
            0 if fixed == result_columns.len() => 0,
            1 if result_columns.len() >= fixed => result_columns.len() - fixed,
            _ => return None,
        };
        let mut out = Vec::with_capacity(result_columns.len());
        for item in &self.items {
            match item {
                ProjItem::Wildcard => {
                    for _ in 0..expanded {
                        out.push(Some(result_columns[out.len()].clone()));
                    }
                }
                ProjItem::Column(c) => out.push(Some(c.clone())),
                ProjItem::Other => out.push(None),
            }
        }
        (out.len() == result_columns.len()).then_some(out)
    }
}

fn dialect(kind: Kind) -> Box<dyn SqlDialect> {
    match kind {
        Kind::MySql => Box::new(MySqlDialect {}),
        Kind::MsSql => Box::new(MsSqlDialect {}),
        Kind::Sqlite => Box::new(SQLiteDialect {}),
        Kind::Postgres | Kind::SupabaseMgmt | Kind::Federated | Kind::Jdbc => Box::new(PostgreSqlDialect {}),
        _ => Box::new(GenericDialect {}),
    }
}

fn ident_parts(name: &ObjectName) -> Option<Vec<String>> {
    name.0
        .iter()
        .map(|p| match p {
            ObjectNamePart::Identifier(i) => Some(i.value.clone()),
            _ => None,
        })
        .collect()
}

/// Parse `sql` and return the single table it selects from, if editable.
pub fn edit_target(kind: Kind, sql: &str) -> Option<EditTarget> {
    let mut stmts = Parser::parse_sql(dialect(kind).as_ref(), sql.trim().trim_end_matches(';')).ok()?;
    if stmts.len() != 1 {
        return None;
    }
    let Statement::Query(q) = stmts.pop()? else { return None };
    if q.with.is_some() || !q.pipe_operators.is_empty() {
        return None;
    }
    let SetExpr::Select(sel) = *q.body else { return None };
    if sel.distinct.is_some() || sel.having.is_some() || sel.into.is_some() || sel.from.len() != 1 {
        return None;
    }
    match &sel.group_by {
        GroupByExpr::Expressions(e, m) if e.is_empty() && m.is_empty() => {}
        _ => return None,
    }
    let from = &sel.from[0];
    if !from.joins.is_empty() {
        return None;
    }
    let TableFactor::Table { name, alias, args: None, .. } = &from.relation else { return None };
    let parts = ident_parts(name)?;
    let table = parts.last()?.clone();
    let schema = (parts.len() >= 2).then(|| parts[parts.len() - 2].clone());
    let alias = alias.as_ref().map(|a| a.name.value.clone());
    // A qualifier must name this table (by alias, or by its own name).
    let qualifier_ok = |q: &[String]| match q.last() {
        None => true,
        Some(last) => alias.as_deref().map_or(last.eq_ignore_ascii_case(&table), |a| last.eq_ignore_ascii_case(a)) || last.eq_ignore_ascii_case(&table),
    };
    let column = |e: &Expr| -> ProjItem {
        match e {
            Expr::Identifier(i) => ProjItem::Column(i.value.clone()),
            Expr::CompoundIdentifier(ids) if ids.len() >= 2 => {
                let q: Vec<String> = ids[..ids.len() - 1].iter().map(|i| i.value.clone()).collect();
                if qualifier_ok(&q) { ProjItem::Column(ids.last().unwrap().value.clone()) } else { ProjItem::Other }
            }
            _ => ProjItem::Other,
        }
    };
    let mut items = Vec::new();
    for item in &sel.projection {
        items.push(match item {
            SelectItem::Wildcard(opts) => {
                if opts.opt_exclude.is_some() || opts.opt_except.is_some() || opts.opt_replace.is_some() || opts.opt_rename.is_some() || opts.opt_ilike.is_some() {
                    return None;
                }
                ProjItem::Wildcard
            }
            SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(n), _) => {
                if !qualifier_ok(&ident_parts(n)?) {
                    return None;
                }
                ProjItem::Wildcard
            }
            SelectItem::UnnamedExpr(e) | SelectItem::ExprWithAlias { expr: e, .. } => column(e),
            _ => ProjItem::Other,
        });
    }
    Some(EditTarget { schema, table, items })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn star_select() {
        let t = edit_target(Kind::Postgres, "select * from public.users where id > 3 order by id limit 10;").unwrap();
        assert_eq!(t.schema.as_deref(), Some("public"));
        assert_eq!(t.table, "users");
        assert_eq!(t.map_columns(&cols(&["id", "name"])).unwrap(), vec![Some("id".into()), Some("name".into())]);
    }

    #[test]
    fn aliased_columns() {
        let t = edit_target(Kind::Postgres, r#"SELECT u.id, u."Name" AS n, lower(email) FROM users u"#).unwrap();
        assert_eq!(t.schema, None);
        assert_eq!(t.map_columns(&cols(&["id", "n", "lower"])).unwrap(), vec![Some("id".into()), Some("Name".into()), None]);
    }

    #[test]
    fn mixed_wildcard() {
        let t = edit_target(Kind::MySql, "SELECT `t`.*, 1 AS one FROM `db`.`t`").unwrap();
        assert_eq!(t.schema.as_deref(), Some("db"));
        assert_eq!(t.map_columns(&cols(&["a", "b", "one"])).unwrap(), vec![Some("a".into()), Some("b".into()), None]);
    }

    #[test]
    fn not_editable() {
        for sql in [
            "select * from a join b on a.id = b.a_id",
            "select count(*) from a group by x",
            "select distinct x from a",
            "with c as (select 1) select * from c",
            "select * from a union select * from b",
            "select * from (select 1) s",
            "update a set x = 1",
            "select 1; select 2",
        ] {
            assert!(edit_target(Kind::Postgres, sql).is_none(), "{sql}");
        }
    }
}
