use futures::StreamExt;
use infra_ingestion::*;

fn fixture(path: &str) -> Vec<u8> {
    let root = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(format!("{root}/{path}")).expect("read fixture")
}

#[tokio::test]
async fn csv_e2e_infer_and_read() {
    let reader = CsvReader::default();
    let data = fixture("sample.csv");

    let inference = reader
        .infer_schema(&data, Some("sample.csv"))
        .expect("csv infer schema");

    assert_eq!(inference.detected_format, DetectedFormat::Csv);
    assert_eq!(inference.sample_columns.len(), 5);

    let cols: Vec<_> = inference
        .sample_columns
        .iter()
        .map(|c| c.canonical_name.clone())
        .collect();
    assert!(cols.contains(&"id".to_string()));
    assert!(cols.contains(&"name".to_string()));
    assert!(cols.contains(&"email".to_string()));
    assert!(cols.contains(&"score".to_string()));
    assert!(cols.contains(&"active".to_string()));

    let mut stream = reader
        .read_batches(&data, inference.schema.clone())
        .expect("csv read batches");
    let mut batches = Vec::new();
    while let Some(Ok(Some(batch))) = stream.next().await {
        batches.push(batch);
    }
    assert!(!batches.is_empty());
    assert!(batches[0].num_rows() > 0);
}

#[tokio::test]
async fn json_e2e_infer_and_read() {
    let reader = JsonReader;
    let data = fixture("sample.json");

    let inference = reader
        .infer_schema(&data, Some("sample.json"))
        .expect("json infer schema");

    assert_eq!(inference.detected_format, DetectedFormat::Json);

    let mut stream = reader
        .read_batches(&data, inference.schema.clone())
        .expect("json read batches");
    let mut batches = Vec::new();
    while let Some(Ok(Some(batch))) = stream.next().await {
        batches.push(batch);
    }
    assert!(!batches.is_empty());
    assert_eq!(batches[0].num_rows(), 5);
}

#[tokio::test]
async fn ndjson_e2e_infer_and_read() {
    let reader = NdjsonReader;
    let data = fixture("sample.ndjson");

    let inference = reader
        .infer_schema(&data, Some("sample.ndjson"))
        .expect("ndjson infer schema");

    assert_eq!(inference.detected_format, DetectedFormat::Ndjson);

    let mut stream = reader
        .read_batches(&data, inference.schema.clone())
        .expect("ndjson read batches");
    let mut batches = Vec::new();
    while let Some(Ok(Some(batch))) = stream.next().await {
        batches.push(batch);
    }
    assert!(!batches.is_empty());
    assert_eq!(batches[0].num_rows(), 4);
}

#[tokio::test]
async fn yaml_e2e_infer_and_read() {
    let reader = YamlReader;
    let data = fixture("sample.yaml");

    let inference = reader
        .infer_schema(&data, Some("sample.yaml"))
        .expect("yaml infer schema");

    assert_eq!(inference.detected_format, DetectedFormat::Yaml);

    let mut stream = reader
        .read_batches(&data, inference.schema.clone())
        .expect("yaml read batches");
    let mut batches = Vec::new();
    while let Some(Ok(Some(batch))) = stream.next().await {
        batches.push(batch);
    }
    assert!(!batches.is_empty());
    assert_eq!(batches[0].num_rows(), 3);
}

#[tokio::test]
async fn parquet_e2e_infer_and_read() {
    let mut buf = Vec::new();
    {
        let schema = std::sync::Arc::new(arrow_schema::Schema::new(vec![
            arrow_schema::Field::new("id", arrow_schema::DataType::Int32, false),
            arrow_schema::Field::new("value", arrow_schema::DataType::Float64, true),
            arrow_schema::Field::new("label", arrow_schema::DataType::Utf8, true),
        ]));
        let id_arr = arrow_array::Int32Array::from(vec![1, 2, 3, 4, 5]);
        let val_arr = arrow_array::Float64Array::from(vec![0.1, 1.2, 2.3, 3.4, 4.5]);
        let lbl_arr = arrow_array::StringArray::from(vec!["a", "b", "c", "d", "e"]);
        let batch = arrow_array::RecordBatch::try_new(
            schema.clone(),
            vec![
                std::sync::Arc::new(id_arr),
                std::sync::Arc::new(val_arr),
                std::sync::Arc::new(lbl_arr),
            ],
        )
        .expect("build batch");
        let mut w =
            parquet::arrow::ArrowWriter::try_new(&mut buf, schema, None).expect("parquet writer");
        w.write(&batch).expect("write batch");
        w.close().expect("close");
    }

    let reader = ParquetReader;
    let inference = reader
        .infer_schema(&buf, Some("test.parquet"))
        .expect("parquet infer schema");

    assert_eq!(inference.detected_format, DetectedFormat::Parquet);
    assert_eq!(inference.sample_columns.len(), 3);
    assert_eq!(inference.row_count_estimate, 5);

    let cols: Vec<_> = inference
        .sample_columns
        .iter()
        .map(|c| c.canonical_name.clone())
        .collect();
    assert!(cols.contains(&"id".to_string()));
    assert!(cols.contains(&"value".to_string()));
    assert!(cols.contains(&"label".to_string()));

    let mut stream = reader
        .read_batches(&buf, inference.schema.clone())
        .expect("parquet read batches");
    let mut batches = Vec::new();
    while let Some(Ok(Some(batch))) = stream.next().await {
        batches.push(batch);
    }
    assert!(!batches.is_empty());
    assert_eq!(batches[0].num_rows(), 5);
}

#[tokio::test]
async fn format_detection_from_extension() {
    let cases = vec![
        ("data.csv", DetectedFormat::Csv),
        ("data.json", DetectedFormat::Json),
        ("data.jsonl", DetectedFormat::Ndjson),
        ("data.ndjson", DetectedFormat::Ndjson),
        ("data.yaml", DetectedFormat::Yaml),
        ("data.yml", DetectedFormat::Yaml),
        ("data.xlsx", DetectedFormat::Excel),
        ("data.xls", DetectedFormat::Excel),
        ("data.parquet", DetectedFormat::Parquet),
        ("data.bin", DetectedFormat::Unknown),
    ];
    for (name, expected) in cases {
        let got = IngestionService::detect_format(Some(name), &[], None);
        assert_eq!(got, expected, "detect_format({name})");
    }
}

#[tokio::test]
async fn format_detection_from_mime() {
    assert_eq!(
        IngestionService::detect_format(None, &[], Some("text/csv")),
        DetectedFormat::Csv
    );
    assert_eq!(
        IngestionService::detect_format(None, &[], Some("application/json")),
        DetectedFormat::Json
    );
    assert_eq!(
        IngestionService::detect_format(None, &[], Some("application/x-yaml")),
        DetectedFormat::Yaml
    );
}

#[tokio::test]
async fn ingestion_service_csv_full_flow() {
    let data = fixture("sample.csv");
    let output = IngestionService
        .ingest(Some("sample.csv"), &data, Some("text/csv"))
        .expect("ingest csv");
    assert_eq!(output.detected_format, DetectedFormat::Csv);
    assert!(!output.tables.is_empty());
    assert!(output.tables[0].row_count > 0);
    assert!(!output.tables[0].columns.is_empty());
}

#[tokio::test]
async fn ingestion_service_json_full_flow() {
    let data = fixture("sample.json");
    let output = IngestionService
        .ingest(Some("sample.json"), &data, Some("application/json"))
        .expect("ingest json");
    assert_eq!(output.detected_format, DetectedFormat::Json);
    assert!(output.tables[0].row_count > 0);
}

#[tokio::test]
async fn ingestion_service_unsupported_format_errors() {
    let data = b"binary garbage \x00\x01\x02";
    let err = IngestionService
        .ingest(Some("file.bin"), data, None)
        .expect_err("should reject unknown");
    assert!(matches!(err, app_assets::AppAssetError::Unprocessable(_)));
}

#[tokio::test]
async fn csv_empty_file_should_have_zero_columns() {
    let data = b"";
    let result = CsvReader::default().infer_schema(data, Some("empty.csv"));
    // Empty CSV: arrow-csv returns an empty schema — should be an error.
    assert!(result.is_err());
}

#[tokio::test]
async fn json_empty_array_errors() {
    let data = b"[]";
    let err = JsonReader
        .infer_schema(data, Some("empty.json"))
        .expect_err("empty json array should error");
    assert!(!err.is_empty());
}

#[tokio::test]
async fn canon_schema_fingerprint_is_stable() {
    let reader = CsvReader::default();
    let data = b"a,b,c\n1,2,3\n4,5,6\n";
    let inf1 = reader.infer_schema(data, Some("t.csv")).unwrap();
    let inf2 = reader.infer_schema(data, Some("t.csv")).unwrap();

    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    for f in inf1.schema.fields() {
        h.update(f.name().as_bytes());
        h.update(format!("{:?}", f.data_type()).as_bytes());
    }
    let fp1 = hex::encode(h.finalize());

    let mut h = sha2::Sha256::new();
    for f in inf2.schema.fields() {
        h.update(f.name().as_bytes());
        h.update(format!("{:?}", f.data_type()).as_bytes());
    }
    let fp2 = hex::encode(h.finalize());
    assert_eq!(fp1, fp2, "schema fingerprint must be stable");
}

#[tokio::test]
async fn ingestion_service_yaml_full_flow() {
    let data = fixture("sample.yaml");
    let output = IngestionService
        .ingest(Some("sample.yaml"), &data, Some("application/x-yaml"))
        .expect("ingest yaml");
    assert_eq!(output.detected_format, DetectedFormat::Yaml);
    assert!(output.tables[0].row_count > 0);
}

#[tokio::test]
async fn csv_different_delimiter() {
    let data = b"a|b|c\n1|2|3\n4|5|6\n";
    let reader = CsvReader {
        delimiter: b'|',
        ..Default::default()
    };
    let inf = reader
        .infer_schema(data, Some("pipe.csv"))
        .expect("pipe csv infer");
    assert_eq!(inf.sample_columns.len(), 3);
    let stream = reader
        .read_batches(data, inf.schema.clone())
        .expect("pipe csv read");
    let batches: Vec<_> = stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .filter_map(std::result::Result::ok)
        .flatten()
        .collect();
    assert_eq!(batches[0].num_rows(), 2);
}

#[tokio::test]
async fn excel_e2e_infer_and_read() {
    // Build a minimal .xlsx via calamine's test utility or inline.
    // We use the fact that calamine can read a simple xlsx binary.
    // Minimal valid XLSX bytes generated offline — 3 columns, 3 data rows + header.
    let xlsx = build_minimal_xlsx();

    let reader = ExcelReader::default();
    let inference = reader
        .infer_schema(&xlsx, Some("test.xlsx"))
        .expect("excel infer schema");

    assert_eq!(inference.detected_format, DetectedFormat::Excel);
    assert!(
        inference.sample_columns.len() >= 3,
        "expected >=3 columns, got {}",
        inference.sample_columns.len()
    );

    let mut stream = reader
        .read_batches(&xlsx, inference.schema.clone())
        .expect("excel read batches");
    let mut batches = Vec::new();
    while let Some(Ok(Some(batch))) = stream.next().await {
        batches.push(batch);
    }
    assert!(!batches.is_empty());
    assert!(batches[0].num_rows() > 0);
}

/// Generate the smallest possible valid .xlsx with a header row + 3 data rows.
fn build_minimal_xlsx() -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::<u8>::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    // [Content_Types].xml
    zip.start_file("[Content_Types].xml", options).unwrap();
    zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="htt
            -p://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels"
            - ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml"
            - ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#,
        ).unwrap();

    // _rels/.rels
    zip.start_file("_rels/.rels", options).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relations
        -hips xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relations
        -hip Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relations
        -hips/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
    )
    .unwrap();

    // xl/_rels/workbook.xml.rels
    zip.start_file("xl/_rels/workbook.xml.rels", options)
        .unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relations
        -hips xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relations
        -hip Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relations
        -hips/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http
        -://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Targe
        -t="sharedStrings.xml"/></Relationships>"#,
    )
    .unwrap();

    // xl/workbook.xml
    zip.start_file("xl/workbook.xml", options).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbo
        -ok xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http:/
        -/schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="
        -Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
    )
    .unwrap();

    // xl/sharedStrings.xml
    zip.start_file("xl/sharedStrings.xml", options).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><sst xmlns="http:/
        -/schemas.openxmlformats.org/spreadsheetml/2006/main" count="12" uniqueCount="12"><si><t>Name</t></si><si><t>Age</t></si><si><t>City</t></si><si><t>Alice</t></si><si><t>30</t></si><si><t>NYC</t></si><si><t>Bob</t></si><si><t>25</t></si><si><t>LA</t></si><si><t>Carol</t></si><si><t>35</t></si><si><t>SF</t></si></sst>"#).unwrap();

    // xl/worksheets/sheet1.xml
    zip.start_file("xl/worksheets/sheet1.xml", options).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c></row><row r="2"><c r="A2" t="s"><v>3</v></c><c r="B2" t="s"><v>4</v></c><c r="C2" t="s"><v>5</v></c></row><row r="3"><c r="A3" t="s"><v>6</v></c><c r="B3" t="s"><v>7</v></c><c r="C3" t="s"><v>8</v></c></row><row r="4"><c r="A4" t="s"><v>9</v></c><c r="B4" t="s"><v>10</v></c><c r="C4" t="s"><v>11</v></c></row></sheetData></worksheet>"#).unwrap();

    //
    zip.finish().unwrap().into_inner()
}
