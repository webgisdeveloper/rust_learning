use crate::cli::DownloadArgs;
use crate::client::{build_client, endpoint_for};
use crate::glob::{expand_remote_keys, shell_expansion_hint};
use anyhow::{Context, bail};
use futures::stream::{self, StreamExt};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAX_CONCURRENT_DOWNLOADS: usize = 8;

pub async fn run_download(args: DownloadArgs, verbose: bool) -> anyhow::Result<()> {
    if args.keys.is_empty() {
        bail!("object key must not be empty");
    }

    let endpoint_url = endpoint_for(&args.r2)?;
    if verbose {
        eprintln!("Endpoint: {}\nBucket: {}", endpoint_url, args.r2.bucket);
    }
    let client = build_client(&endpoint_url, &args.r2.access_key, &args.r2.secret_key);

    let keys = expand_remote_keys(&client, &args.r2.bucket, &args.keys).await?;

    if keys.is_empty() {
        bail!("no objects to download");
    }

    if keys.len() > 1 {
        if let Some(out) = &args.output {
            if out.exists() && out.is_file() {
                bail!(
                    "--output must be a directory when downloading multiple files: {}",
                    out.display()
                );
            }
            if verbose {
                eprintln!(
                    "Keys: {} ({} matched)\nOutput dir: {}",
                    keys.join(", "),
                    keys.len(),
                    out.display()
                );
            }
        } else if verbose {
            eprintln!("Keys: {} ({} matched)", keys.join(", "), keys.len());
        }
    } else if verbose {
        eprintln!("Key: {}", keys[0]);
    }

    let mut tasks = Vec::with_capacity(keys.len());
    for key in &keys {
        let output = destination_for(key, keys.len(), args.output.as_deref())?;
        tasks.push((key.clone(), output));
    }
    ensure_unique_destinations(&tasks)?;

    let client_ref = &client;
    let bucket_ref = &args.r2.bucket;
    let force = args.force;

    let results = stream::iter(tasks)
        .map(|(key, output)| async move {
            if output.exists() && !force {
                return (
                    key,
                    Err(anyhow::anyhow!(
                        "destination already exists: {}; use --force to overwrite",
                        output.display()
                    )),
                );
            }

            if let Some(parent) = output.parent()
                && !parent.as_os_str().is_empty()
                && let Err(e) = tokio::fs::create_dir_all(parent).await
            {
                return (
                    key,
                    Err(anyhow::anyhow!(
                        "failed to create directory {}: {e}",
                        parent.display()
                    )),
                );
            }

            if verbose {
                eprintln!(
                    "Downloading s3://{}/{} -> {}",
                    bucket_ref,
                    key,
                    output.display()
                );
            }

            let res = download(client_ref, bucket_ref, &key, &output, force, verbose).await;
            (key, res)
        })
        .buffered(MAX_CONCURRENT_DOWNLOADS)
        .collect::<Vec<_>>()
        .await;

    if keys.len() == 1 {
        return results.into_iter().next().expect("one download").1;
    }

    let mut downloaded = 0usize;
    let mut failures = Vec::new();
    for (key, res) in results {
        match res {
            Ok(()) => downloaded += 1,
            Err(e) => failures.push(format!("{key}: {e:#}")),
        }
    }

    if !failures.is_empty() {
        bail!(
            "downloaded {downloaded}/{} file(s); failures:\n{}",
            keys.len(),
            failures.join("\n")
        );
    }

    if verbose {
        eprintln!("Downloaded {downloaded} file(s)");
    }

    Ok(())
}

fn destination_for(key: &str, key_count: usize, output: Option<&Path>) -> anyhow::Result<PathBuf> {
    if key_count == 1 {
        if let Some(path) = output {
            if path.is_dir() {
                let fname = Path::new(key)
                    .file_name()
                    .with_context(|| format!("object key does not contain a filename: {key}"))?;
                return Ok(path.join(fname));
            }
            return derive_output_path(key, Some(path.to_path_buf()));
        }
        return derive_output_path(key, None);
    }

    let dir = output.unwrap_or(Path::new("."));
    let fname = Path::new(key)
        .file_name()
        .with_context(|| format!("object key does not contain a filename: {key}"))?;
    Ok(dir.join(fname))
}

fn ensure_unique_destinations(tasks: &[(String, PathBuf)]) -> anyhow::Result<()> {
    let mut seen: HashMap<&Path, &str> = HashMap::new();
    for (key, path) in tasks {
        if let Some(prev) = seen.insert(path.as_path(), key.as_str()) {
            bail!(
                "multiple objects map to {}: {prev} and {key}; download them separately or with distinct --output paths",
                path.display()
            );
        }
    }
    Ok(())
}

pub fn derive_output_path(key: &str, output: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    if let Some(output) = output {
        return Ok(output);
    }

    Path::new(key)
        .file_name()
        .filter(|name| !name.is_empty())
        .map(PathBuf::from)
        .context("object key does not contain a filename; provide --output")
}

fn partial_download_path(output: &Path, key: &str) -> PathBuf {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    output.hash(&mut hasher);
    let name = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    let tmp_name = format!(".{name}.{}.{}.partial", std::process::id(), hasher.finish());
    match output.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

async fn download(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    key: &str,
    output: &Path,
    force: bool,
    verbose: bool,
) -> anyhow::Result<()> {
    let response = match client.get_object().bucket(bucket).key(key).send().await {
        Ok(response) => response,
        Err(aws_sdk_s3::error::SdkError::ServiceError(error)) if error.err().is_no_such_key() => {
            let hint = shell_expansion_hint(key);
            bail!("object not found in s3://{bucket}/{key}{hint}");
        }
        Err(error) => {
            return Err(error).context(
                "get_object failed — check bucket, key, credentials, endpoint and network",
            );
        }
    };

    let partial = partial_download_path(output, key);
    let write_result = async {
        let mut body = response.body.into_async_read();
        let mut file = tokio::fs::File::create(&partial)
            .await
            .with_context(|| format!("failed to create {}", partial.display()))?;
        let bytes = tokio::io::copy(&mut body, &mut file)
            .await
            .with_context(|| format!("failed to write {}", partial.display()))?;
        file.sync_all()
            .await
            .with_context(|| format!("failed to flush {}", partial.display()))?;
        Ok::<u64, anyhow::Error>(bytes)
    }
    .await;

    let bytes = match write_result {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(err);
        }
    };

    // Recheck after the body is durable so --force is the only path that replaces
    // an existing file, and a failed GET never truncates it.
    if output.exists() && !force {
        let _ = tokio::fs::remove_file(&partial).await;
        bail!(
            "destination already exists: {}; use --force to overwrite",
            output.display()
        );
    }

    if let Err(err) = tokio::fs::rename(&partial, output).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(err).with_context(|| {
            format!(
                "failed to replace {} with downloaded data",
                output.display()
            )
        });
    }

    if verbose {
        eprintln!(
            "Downloaded s3://{bucket}/{key} -> {} ({} bytes)",
            output.display(),
            bytes
        );
    }
    println!("Downloaded s3://{bucket}/{key} to {}", output.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_output_path_from_key() {
        assert_eq!(
            derive_output_path("images/photo.jpg", None).unwrap(),
            PathBuf::from("photo.jpg")
        );
    }

    #[test]
    fn preserves_explicit_output_path() {
        let output = PathBuf::from("downloads/photo.jpg");
        assert_eq!(
            derive_output_path("images/photo.jpg", Some(output.clone())).unwrap(),
            output
        );
    }

    #[test]
    fn rejects_basename_collisions() {
        let tasks = vec![
            ("images/a.jpg".to_string(), PathBuf::from("a.jpg")),
            ("other/a.jpg".to_string(), PathBuf::from("a.jpg")),
        ];
        let err = ensure_unique_destinations(&tasks).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("a.jpg"));
        assert!(msg.contains("images/a.jpg"));
        assert!(msg.contains("other/a.jpg"));
    }

    #[test]
    fn partial_path_stays_beside_destination() {
        let output = PathBuf::from("downloads/photo.jpg");
        let partial = partial_download_path(&output, "images/photo.jpg");
        assert_eq!(partial.parent(), output.parent());
        assert_ne!(partial, output);
        assert!(
            partial
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with('.')
        );
    }
}
