//! Run the ignored cases with tools/test-native-presets.py against disposable databases.
use rexa_drivers::*;

// Exercise saved provider routing through the real native driver, including the grid.
#[tokio::test]
#[ignore = "requires disposable PostgreSQL and MariaDB servers"]
async fn sql_presets() {
    for (var, schema, ids) in [
        ("REXA_TEMP_PG", "public", &["postgresql", "citus", "greenplum", "alloydb", "aurora-postgres", "edb", "materialize", "risingwave", "questdb", "cratedb", "cockroachdb", "yugabytedb", "redshift", "timescale", "neon", "supabase"][..]),
        ("REXA_TEMP_MYSQL", "rexa_test", &["mysql", "mariadb", "tidb", "singlestore", "oceanbase", "starrocks", "doris", "vitess", "aurora-mysql", "planetscale"][..]),
    ] {
        let url = std::env::var(var).unwrap();
        for id in ids {
            let d = connect_detect(id, &url).await.unwrap();
            d.ping().await.unwrap();
            assert!(d.schemas().await.unwrap().iter().any(|s| s == schema));
            let name = format!("preset_{}", id.replace('-', "_"));
            let table = TableRef::new(schema, &name);
            d.execute(&format!("CREATE TABLE {name} (id INT PRIMARY KEY, label VARCHAR(80))"), 1).await.unwrap();
            assert!(d.tables(schema).await.unwrap().iter().any(|t| t.name == name));
            assert_eq!(d.table_structure(&table).await.unwrap().len(), 2);
            let key = vec![("id".to_owned(), Value::Int(7))];
            d.insert_rows(&table, &[vec![("id".into(), Value::Int(7)), ("label".into(), "O'Brien".into())]]).await.unwrap();
            let q = TableQuery { table: table.clone(), limit: 5, with_count: true, ..Default::default() };
            let page = d.read_table(&q).await.unwrap();
            assert_eq!(page.total_count, Some(1));
            assert_eq!(page.result.rows[0][1], Cell::Text("O'Brien".into()));
            d.update_rows(&table, &[RowUpdate { r#where: key.clone(), set: vec![("label".into(), "edited".into())] }]).await.unwrap();
            drop(d);
            let d = connect_detect(id, &url).await.unwrap();
            assert_eq!(d.read_table(&q).await.unwrap().result.rows[0][1], Cell::Text("edited".into()));
            assert_eq!(d.delete_rows(&table, &[key]).await.unwrap(), 1);
            assert_eq!(d.read_table(&q).await.unwrap().total_count, Some(0));
            d.execute(&format!("DROP TABLE {name}"), 1).await.unwrap();
            eprintln!("passed: {id} on {schema}");
        }
    }
}

#[tokio::test]
async fn coordinator_protocols() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    for engine in ["presto", "trino"] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let fixture = tokio::spawn(async move {
            for (sql, response) in [
                ("SHOW CATALOGS", r#"{"columns":[{"name":"Catalog"}],"data":[["hive"]]}"#),
                ("SHOW SCHEMAS FROM \"hive\"", r#"{"columns":[{"name":"Schema"}],"data":[["main"]]}"#),
                ("SELECT 42", r#"{"nextUri":"/page","columns":[{"name":"n","type":"integer"}]}"#),
                ("", r#"{"data":[[42]]}"#),
                ("SELECT bad", r#"{"error":{"message":"bad query"}}"#),
                ("SELECT 2", r#"{"nextUri":"https://other.invalid/page"}"#),
            ] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut io = BufReader::new(stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(io.read_line(&mut headers).await.unwrap() > 0);
                }
                let headers = headers.to_lowercase();
                assert!(headers.starts_with(if sql.is_empty() { "get /page " } else { "post /v1/statement " }));
                for (key, value) in [("user","tester"), ("catalog","hive"), ("schema","main")] {
                    assert!(headers.contains(&format!("x-{engine}-{key}: {value}\r\n")));
                }
                let mut body = vec![0; sql.len()];
                io.read_exact(&mut body).await.unwrap();
                assert_eq!(body, sql.as_bytes());
                let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}", response.len());
                io.get_mut().write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let url = format!("{engine}://tester@{addr}?catalog=hive&schema=main");
        assert_eq!(detect::detect_provider(&url, None).unwrap().id(), engine);
        assert_eq!(Kind::detect("", &url), Some(Kind::Trino));
        let d = connect_detect(engine, &url).await.unwrap();
        assert_eq!(d.databases().await.unwrap(), ["hive"]);
        assert_eq!(d.schemas().await.unwrap(), ["main"]);
        assert_eq!(d.execute("SELECT 42", 1).await.unwrap().rows[0][0], Cell::Text("42".into()));
        assert!(d.execute("SELECT bad", 1).await.unwrap_err().to_string().contains("bad query"));
        assert!(d.execute("SELECT 2", 1).await.unwrap_err().to_string().contains("different origin"));
        fixture.await.unwrap();
    }
}
