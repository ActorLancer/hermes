use anyhow::Context;
use api_server::openapi::write_all_openapi_files;

use crate::cli::{OpenApiArgs, OpenApiCommands};

pub fn run(args: OpenApiArgs) -> anyhow::Result<()> {
    let OpenApiCommands::Export(args) = args.command;

    if args.output_dir.exists() {
        std::fs::remove_dir_all(&args.output_dir).with_context(|| {
            format!(
                "failed to clean openapi output dir: {}",
                args.output_dir.display()
            )
        })?;
    }
    std::fs::create_dir_all(&args.output_dir).with_context(|| {
        format!(
            "failed to create openapi output dir: {}",
            args.output_dir.display()
        )
    })?;

    write_all_openapi_files(args.output_dir, args.format.into())
        .context("failed to export OpenAPI files")?;

    Ok(())
}
