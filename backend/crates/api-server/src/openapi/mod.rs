use anyhow::{Context, Result};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    sync::OnceLock,
};
use tempfile::NamedTempFile;
use utoipa::OpenApi;

mod health;

pub use health::HealthApiDoc;

type ApiDocRegistry = &'static [&'static (dyn ApiDocProvider + Sync)];

static API_DOCS_REGISTRY: OnceLock<ApiDocRegistry> = OnceLock::new();

/// 用于抽象不同 OpenAPI 实现的 trait
pub trait ApiDocProvider {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi;
    fn get_name(&self) -> &'static str;
}

pub fn get_api_docs_registry() -> ApiDocRegistry {
    API_DOCS_REGISTRY.get_or_init(|| &[&HealthApiDoc])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenApiOutputFormat {
    Json,
    Yaml,
}

pub fn write_openapi_doc_to_file(
    path: impl AsRef<Path>,
    format: OpenApiOutputFormat,
    openapi: utoipa::openapi::OpenApi,
) -> Result<()> {
    let path = path.as_ref();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create dir failed: {}", parent.display()))?
    }

    // 临时文件（原子写）
    let mut temp_file = NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))
        .context("create temp file failed")?;

    {
        let mut writer = BufWriter::new(&mut temp_file);

        match format {
            OpenApiOutputFormat::Json => {
                serde_json::to_writer_pretty(&mut writer, &openapi)
                    .context("serialize openapi failed")?;
            }
            OpenApiOutputFormat::Yaml => {
                serde_yaml::to_writer(&mut writer, &openapi).context("serialize openapi failed")?;
            }
        }

        writer.flush()?;
    }

    // 原子替换
    temp_file
        .persist(path)
        .map_err(|e| e.error)
        .with_context(|| format!("persist file failed: {}", path.display()))?;

    Ok(())
}

pub fn write_all_openapi_files(path: impl AsRef<Path>, format: OpenApiOutputFormat) -> Result<()> {
    let api_docs = get_api_docs_registry();

    for &api_doc in api_docs {
        let openapi = api_doc.as_openapi();
        let mut file_path = path.as_ref().to_path_buf();
        file_path.push(api_doc.get_name());
        match format {
            OpenApiOutputFormat::Json => file_path.set_extension("json"),
            OpenApiOutputFormat::Yaml => file_path.set_extension("yaml"),
        };
        let path_name = file_path.display().to_string();
        write_openapi_doc_to_file(file_path, format, openapi)?;
        println!("generated: {}", path_name);
    }

    Ok(())
}
