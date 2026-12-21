//! Keeps the database replaceable: nobody writes SQL, and only src/store knows the database library.
use std::{fs, path::Path};

fn check(dir: &Path) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() { check(&p); continue }
        let text = fs::read_to_string(&p).unwrap();
        // The only exception: tests need to create empty databases, which the query builder can't do.
        let text = if p.ends_with("store/tests.rs") { text.replacen("server.execute_unprepared(&format!(\"CREATE DATABASE {name}\"))", "", 1) } else { text };
        for word in ["SELECT ", "INSERT INTO", "DELETE FROM", "UPDATE ", "CREATE ", "ALTER TABLE", "DROP ", "execute_unprepared", "execute_raw", "query_one_raw", "query_all_raw", "from_raw_sql", "Statement::from", "Expr::cust", "sqlx::query", "raw_sql"] {
            assert!(!text.contains(word), "{} contains {word:?}; use the query builder instead", p.display());
        }
        if !p.components().any(|c| c.as_os_str() == "store") { assert!(!text.contains("sea_orm"), "{}: database code belongs in src/store", p.display()) }
    }
}

#[test]
fn nobody_writes_sql() { check(Path::new("src")) }
