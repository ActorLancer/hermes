use anyhow::{Context, Result};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};
use tempfile::NamedTempFile;

pub use utoipa::OpenApi;

mod health;

// 向外部导出 APIDOC
pub use health::HealthApiDoc;

pub fn write_openapi_file<T: OpenApi>(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create dir failed: {}", parent.display()))?;
    }

    let openapi = T::openapi();

    // 临时文件（原子写）
    let mut temp_file = NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))
        .context("create temp file failed")?;

    {
        let mut writer = BufWriter::new(&mut temp_file);

        serde_json::to_writer_pretty(&mut writer, &openapi).context("serialize openapi failed")?;

        writer.flush()?;
    }

    // 原子替换
    temp_file
        .persist(path)
        .map_err(|e| e.error)
        .with_context(|| format!("persist file failed: {}", path.display()))?;

    Ok(())
}
