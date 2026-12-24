use super::*;
use anyhow::ensure;
use std::io::{BufWriter, Write};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

fn mask_fields(doc: &mut Bson, table: &str, config: &rexa_store::masking::MaskConfig) {
    match doc {
        Bson::Document(fields) => {
            for (key, value) in fields.iter_mut() {
                // MongoDB prohibits dots in database names, but permits them in collection names.
                let collection = table.split_once('.').map_or(table, |(_, name)| name);
                if let Some(strategy) = config
                    .rules
                    .iter()
                    .find(|rule| {
                        use rexa_store::masking::glob_match;
                        glob_match(rule.column.trim(), key)
                            && rule.table.as_deref().is_none_or(|pattern| {
                                let pattern = pattern.trim();
                                pattern.is_empty()
                                    || glob_match(pattern, table)
                                    || glob_match(pattern, collection)
                            })
                    })
                    .map(|rule| rule.strategy)
                {
                    if !matches!(value, Bson::Null) {
                        let text = value
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string());
                        *value = rexa_store::masking::mask_value(strategy, &text)
                            .map_or(Bson::Null, Bson::String);
                    }
                } else {
                    mask_fields(value, table, config);
                }
            }
        }
        Bson::Array(items) => {
            for item in items {
                mask_fields(item, table, config);
            }
        }
        _ => {}
    }
}

pub(super) async fn write_archive(driver: &MongoDriver, req: MongoExport) -> Result<u64> {
    let mut cancelled = req.cancel.subscribe();
    tokio::select! {
        biased;
        _ = cancelled.wait_for(|flag| *flag) => anyhow::bail!("Export cancelled"),
        result = stream_archive(driver, req) => result,
    }
}

async fn stream_archive(driver: &MongoDriver, req: MongoExport) -> Result<u64> {
    let check = || -> Result<()> {
        ensure!(!*req.cancel.borrow(), "Export cancelled");
        Ok(())
    };
    check()?;
    ensure!(
        !req.collections.is_empty(),
        "Select at least one collection"
    );
    let db = driver.client.database(&req.database);
    let available = driver.mongo_collections(&req.database).await?;
    ensure!(
        req.collections
            .iter()
            .all(|n| available.binary_search(n).is_ok()),
        "Collection list changed. Refresh and retry."
    );
    let mut tmp = tempfile::NamedTempFile::new_in(
        req.destination
            .parent()
            .unwrap_or_else(|| std::path::Path::new(".")),
    )?;
    let mut zip = ZipWriter::new(BufWriter::new(tmp.as_file_mut()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut total = 0u64;
    let mut manifest = Vec::new();
    for (i, name) in req.collections.iter().enumerate() {
        check()?;
        (req.progress)(i, name);
        // Keep entries flat and distinct even on case-insensitive filesystems.
        let safe: String = name
            .chars()
            .take(100)
            .map(|c| {
                if c.is_ascii_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let ext = if req.format == MongoFormat::Bson {
            "bson"
        } else {
            "json"
        };
        let file = format!("{:04}-{safe}.{ext}", i + 1);
        zip.start_file(&file, options.large_file(true))?;
        let mut cursor = db
            .collection::<Document>(name)
            .find(doc! {})
            .batch_size(256)
            .await?;
        let mut count = 0u64;
        if req.format != MongoFormat::Bson {
            zip.write_all(b"[")?;
        }
        let table = format!("{}.{name}", req.database);
        while let Some(document) = cursor.try_next().await? {
            check()?;
            let mut value = Bson::Document(document);
            if req.mask.enabled && req.mask.apply_to_exports {
                mask_fields(&mut value, &table, &req.mask);
            }
            match req.format {
                MongoFormat::Bson => value.as_document().unwrap().to_writer(&mut zip)?,
                format => {
                    if count != 0 {
                        zip.write_all(b",\n")?;
                    }
                    let json = if format == MongoFormat::ExtendedJson {
                        value.into_canonical_extjson()
                    } else {
                        value.into_relaxed_extjson()
                    };
                    serde_json::to_writer(&mut zip, &json)?;
                }
            }
            count += 1;
        }
        if req.format != MongoFormat::Bson {
            zip.write_all(b"]")?;
        }
        total += count;
        manifest.push(serde_json::json!({"collection": name, "file": file, "documents": count}));
    }
    zip.start_file("manifest.json", options)?;
    serde_json::to_writer(
        &mut zip,
        &serde_json::json!({"database":req.database,"collections":manifest}),
    )?;
    zip.finish()?.flush()?;
    tmp.as_file().sync_all()?;
    check()?;
    tmp.persist(req.destination)?;
    Ok(total)
}
