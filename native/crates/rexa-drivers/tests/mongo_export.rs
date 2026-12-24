#![cfg(feature = "mongodb")]
use mongodb::{
    bson::{doc, oid::ObjectId, Document},
    Client,
};
use rexa_drivers::{connect, Kind, MongoExport, MongoFormat};
use rexa_store::masking::{MaskConfig, MaskRule, MaskStrategy};
use std::{io::Read, sync::Arc};

#[tokio::test]
#[ignore = "requires a disposable mongod on REXA_MONGO_TEST_PORT"]
async fn bulk_export() -> anyhow::Result<()> {
    let port: u16 = std::env::var("REXA_MONGO_TEST_PORT")?.parse()?;
    let name = format!("rexatest_{}", ObjectId::new().to_hex());
    let uri = format!("mongodb://127.0.0.1:{port}/{name}?directConnection=true");
    let db = Client::with_uri_str(&uri).await?.database(&name);
    db.create_collection("empty").await?;
    db.collection::<Document>("orders").insert_many((0..10001).map(|i| doc!{"i": i, "secret":"hidden", "nested":[{"secret":"hidden"}], "date":mongodb::bson::DateTime::from_millis(100)})).await?;
    db.collection::<Document>("logs.2026")
        .insert_one(doc! {"value":i64::MAX,"secret":"hidden","nested":[{"secret":"hidden"}]})
        .await?;
    db.run_command(doc! {"create":"orders_view","viewOn":"orders","pipeline":[]})
        .await?;
    let driver = connect(Kind::MongoDb, &uri).await?;
    let names = driver.mongo_collections(&name).await?;
    assert_eq!(names, ["empty", "logs.2026", "orders"]);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("export.zip");
    let request = |format| MongoExport {
        database: name.clone(),
        collections: names.clone(),
        format,
        destination: path.clone(),
        mask: MaskConfig {
            enabled: true,
            apply_to_exports: true,
            rules: vec![
                MaskRule {
                    table: Some("logs.2026".into()),
                    column: "secret".into(),
                    strategy: MaskStrategy::Null,
                },
                MaskRule {
                    table: Some("orders".into()),
                    column: "secret".into(),
                    strategy: MaskStrategy::Null,
                },
            ],
            ..Default::default()
        },
        cancel: Arc::new(tokio::sync::watch::Sender::new(false)),
        progress: Box::new(|_, _| {}),
    };
    for format in [
        MongoFormat::Json,
        MongoFormat::ExtendedJson,
        MongoFormat::Bson,
    ] {
        assert_eq!(driver.export_mongo(request(format)).await?, 10002);
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&path)?)?;
        assert_eq!(zip.len(), 4);
        let meta: serde_json::Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
        for entry in meta["collections"].as_array().unwrap() {
            let count = entry["documents"].as_u64().unwrap() as usize;
            let mut bytes = Vec::new();
            zip.by_name(entry["file"].as_str().unwrap())?
                .read_to_end(&mut bytes)?;
            assert!(!bytes.windows(6).any(|s| s == b"hidden"));
            if format == MongoFormat::Bson {
                let mut stream = bytes.as_slice();
                for _ in 0..count {
                    let d = Document::from_reader(&mut stream)?;
                    if count > 1 {
                        d.get_object_id("_id")?;
                        d.get_datetime("date")?;
                    }
                }
                assert!(stream.is_empty());
            } else {
                let docs: Vec<serde_json::Value> = serde_json::from_slice(&bytes)?;
                assert_eq!(docs.len(), count);
                if count > 1 {
                    assert_eq!(count, 10001);
                    assert!(docs[0]["_id"]["$oid"].is_string());
                    if format == MongoFormat::ExtendedJson {
                        assert_eq!(docs[0]["date"]["$date"]["$numberLong"], "100");
                    }
                }
            }
        }
    }
    let mut selected = request(MongoFormat::Json);
    selected.collections = vec!["logs.2026".to_owned()];
    assert_eq!(driver.export_mongo(selected).await?, 1);
    let original = std::fs::read(&path)?;
    let mut cancelled = request(MongoFormat::Json);
    let flag = cancelled.cancel.clone();
    cancelled.progress = Box::new(move |i, _| {
        if i == 1 {
            flag.send_replace(true);
        }
    });
    assert!(driver.export_mongo(cancelled).await.is_err());
    assert_eq!(original, std::fs::read(&path)?);
    assert_eq!(dir.path().read_dir()?.count(), 1);
    if std::env::var_os("REXA_MONGO_TEST_STALL").is_some() {
        use tokio::time::{sleep, timeout, Duration};
        let admin = Client::with_uri_str(&uri).await?.database("admin");
        for command in ["listCollections", "getMore"] {
            admin
                .run_command(doc! {
                    "configureFailPoint": "failCommand", "mode":{"times":1},
                    "data":{"failCommands":[command],"blockConnection":true,"blockTimeMS":5000}
                })
                .await?;
            let stalled = request(MongoFormat::Bson);
            let signal = stalled.cancel.clone();
            let export = tokio::spawn({
                let driver = driver.clone();
                async move { driver.export_mongo(stalled).await }
            });
            sleep(Duration::from_millis(250)).await;
            assert!(!export.is_finished());
            signal.send_replace(true);
            let error = timeout(Duration::from_secs(2), export).await??.unwrap_err();
            assert_eq!(error.to_string(), "Export cancelled");
            assert_eq!(original, std::fs::read(&path)?);
        }
    }
    db.drop().await?;
    Ok(())
}
