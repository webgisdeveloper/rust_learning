use crate::cli::UploadArgs;
use crate::client::{build_client, endpoint_for, get_hostname};
use crate::glob::expand_file_patterns;
use anyhow::{Context, bail};
use aws_sdk_s3::primitives::ByteStream;
use futures::stream::{self, StreamExt};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAX_CONCURRENT_UPLOADS: usize = 8;

pub async fn run_upload(args: UploadArgs, verbose: bool) -> anyhow::Result<()> {
    let files = expand_file_patterns(&args.files)?;

    if files.is_empty() {
        bail!("no files to upload");
    }

    if args.key.is_some() && files.len() > 1 {
        bail!(
            "cannot use --key with multiple files / wildcard patterns; use --folder to set a prefix instead"
        );
    }
    if args.content_type.is_some() && files.len() > 1 {
        bail!(
            "cannot use --content-type with multiple files / wildcard patterns; it would be applied to every file"
        );
    }

    for file in &files {
        if !file.exists() {
            bail!("file not found: {}", file.display());
        }
        if !file.is_file() {
            bail!("not a file: {} (directories not supported)", file.display());
        }
    }

    let mut tasks = Vec::with_capacity(files.len());
    for file in &files {
        let key = resolve_key(file, args.key.clone(), args.folder.as_deref())?;
        tasks.push((file.clone(), key));
    }
    ensure_unique_keys(&tasks)?;

    let endpoint_url = endpoint_for(&args.r2)?;
    if verbose {
        if files.len() == 1 {
            eprintln!(
                "Endpoint: {}\nBucket: {}\nFile: {}",
                endpoint_url,
                args.r2.bucket,
                files[0].display()
            );
        } else {
            eprintln!(
                "Endpoint: {}\nBucket: {}\nFiles: {} ({} matched)",
                endpoint_url,
                args.r2.bucket,
                files
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                files.len()
            );
        }
    }

    let client = build_client(&endpoint_url, &args.r2.access_key, &args.r2.secret_key);

    let client_ref = &client;
    let bucket_ref = &args.r2.bucket;
    let content_type_ref = &args.content_type;
    let description_ref = &args.description;

    let results = stream::iter(tasks)
        .map(|(file, key)| async move {
            let ct = content_type_ref.clone();
            let desc = description_ref.clone();
            let res = upload(client_ref, bucket_ref, &key, &file, ct, desc, verbose).await;
            (file, res)
        })
        .buffered(MAX_CONCURRENT_UPLOADS)
        .collect::<Vec<_>>()
        .await;

    if files.len() == 1 {
        return results.into_iter().next().expect("one upload").1;
    }

    let mut uploaded = 0usize;
    let mut failures = Vec::new();
    for (file, res) in results {
        match res {
            Ok(()) => uploaded += 1,
            Err(e) => failures.push(format!("{}: {e:#}", file.display())),
        }
    }

    if !failures.is_empty() {
        bail!(
            "uploaded {uploaded}/{} file(s); failures:\n{}",
            files.len(),
            failures.join("\n")
        );
    }

    if verbose {
        eprintln!(
            "Uploaded {uploaded} file(s) to s3://{}/{}",
            args.r2.bucket,
            args.folder.as_deref().unwrap_or("")
        );
    }

    Ok(())
}

fn ensure_unique_keys(tasks: &[(PathBuf, String)]) -> anyhow::Result<()> {
    let mut seen: HashMap<&str, &Path> = HashMap::new();
    for (file, key) in tasks {
        if let Some(prev) = seen.insert(key.as_str(), file.as_path()) {
            bail!(
                "multiple files map to object key {key}: {} and {}",
                prev.display(),
                file.display()
            );
        }
    }
    Ok(())
}

fn resolve_key(file: &Path, key: Option<String>, folder: Option<&str>) -> anyhow::Result<String> {
    let base = key.unwrap_or_else(|| derive_key(file));
    let base = base.trim().trim_start_matches('/');
    if base.is_empty() {
        bail!("object key must not be empty; provide --key");
    }

    let Some(folder) = folder.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(base.to_string());
    };
    let normalized = folder
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if normalized.is_empty() {
        bail!("folder must not be empty; provide a valid folder name");
    }
    Ok(format!("{normalized}/{base}"))
}

fn derive_key(file: &Path) -> String {
    file.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "upload".to_string())
}

async fn upload(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    key: &str,
    file: &Path,
    content_type: Option<String>,
    description: Option<String>,
    verbose: bool,
) -> anyhow::Result<()> {
    let content_type = content_type.unwrap_or_else(|| {
        mime_guess::from_path(file)
            .first()
            .map(|mime| mime.to_string())
            .unwrap_or_else(|| "application/octet-stream".to_string())
    });

    let body = ByteStream::from_path(file)
        .await
        .with_context(|| format!("failed to read {}", file.display()))?;

    let host = get_hostname();

    if verbose {
        let length = tokio::fs::metadata(file)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        let desc_info = description
            .as_deref()
            .map(|d| format!(", description: \"{d}\""))
            .unwrap_or_default();
        eprintln!(
            "Uploading {} ({} bytes) -> s3://{}/{} as {content_type} (host: {host}{desc_info})",
            file.display(),
            length,
            bucket,
            key,
        );
    }

    let mut request = client
        .put_object()
        .bucket(bucket)
        .key(key)
        .content_type(content_type)
        .metadata("host", host)
        .body(body);
    if let Some(description) = description {
        request = request.metadata("description", description);
    }

    request
        .send()
        .await
        .context("put_object failed — check bucket, credentials, endpoint and network")?;

    println!("Uploaded {} to s3://{}/{}", file.display(), bucket, key);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_key_from_file_name() {
        assert_eq!(derive_key(Path::new("a/b/photo.jpg")), "photo.jpg");
    }

    #[test]
    fn resolves_key_with_folder_and_strips_slashes() {
        assert_eq!(
            resolve_key(Path::new("a/b/photo.jpg"), None, Some("my-folder")).unwrap(),
            "my-folder/photo.jpg"
        );
        assert_eq!(
            resolve_key(Path::new("photo.jpg"), Some("/images/x.jpg".into()), None).unwrap(),
            "images/x.jpg"
        );
        assert_eq!(
            resolve_key(
                Path::new("photo.jpg"),
                Some("x.jpg".into()),
                Some(" /a//b/ ")
            )
            .unwrap(),
            "a/b/x.jpg"
        );
        assert!(resolve_key(Path::new("photo.jpg"), Some("   ".into()), None).is_err());
        assert!(resolve_key(Path::new("photo.jpg"), Some("///".into()), None).is_err());
        assert!(resolve_key(Path::new("photo.jpg"), Some("x.jpg".into()), Some("///")).is_err());
        assert_eq!(
            resolve_key(Path::new("photo.jpg"), None, Some("   ")).unwrap(),
            "photo.jpg"
        );
    }

    #[test]
    fn rejects_duplicate_object_keys() {
        let tasks = vec![
            (PathBuf::from("a/photo.jpg"), "photo.jpg".to_string()),
            (PathBuf::from("b/photo.jpg"), "photo.jpg".to_string()),
        ];
        let err = ensure_unique_keys(&tasks).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("photo.jpg"));
        assert!(msg.contains("a/photo.jpg"));
        assert!(msg.contains("b/photo.jpg"));
    }
}
