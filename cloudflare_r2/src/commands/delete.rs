use crate::cli::DeleteArgs;
use crate::client::{build_client, endpoint_for};
use crate::glob::{expand_remote_keys, is_glob_pattern, shell_expansion_hint};
use anyhow::{Context, bail};
use aws_sdk_s3::types::{Delete, ObjectIdentifier};
use std::collections::HashSet;
use std::io::{IsTerminal, Write};

const DELETE_BATCH_SIZE: usize = 1000;

pub async fn run_delete(args: DeleteArgs, verbose: bool) -> anyhow::Result<()> {
    if args.keys.is_empty() {
        bail!("object key must not be empty");
    }

    let patterned = args.keys.iter().any(|key| is_glob_pattern(key.trim()));

    let endpoint_url = endpoint_for(&args.r2)?;
    if verbose {
        eprintln!("Endpoint: {}\nBucket: {}", endpoint_url, args.r2.bucket);
    }

    let client = build_client(&endpoint_url, &args.r2.access_key, &args.r2.secret_key);

    let keys = expand_remote_keys(&client, &args.r2.bucket, &args.keys).await?;

    if keys.is_empty() {
        bail!("no objects to delete");
    }

    if verbose && !patterned {
        if keys.len() == 1 {
            eprintln!("Key: {}", keys[0]);
        } else {
            eprintln!("Keys: {} ({} matched)", keys.join(", "), keys.len());
        }
    }

    if patterned {
        confirm_pattern_delete(&keys, args.yes)?;
    }

    // A single literal key still uses HeadObject so a missing object is an error.
    // Wildcard and multi-key deletes use DeleteObjects (idempotent, no pre-check).
    if keys.len() == 1 && !patterned {
        return delete_one(&client, &args.r2.bucket, &keys[0], verbose).await;
    }

    let (deleted, failures) = delete_batches(&client, &args.r2.bucket, &keys, verbose).await?;
    if !failures.is_empty() {
        bail!(
            "deleted {deleted}/{} object(s); failures:\n{}",
            keys.len(),
            failures.join("\n")
        );
    }

    if verbose && keys.len() > 1 {
        eprintln!("Deleted {deleted} object(s) from s3://{}/", args.r2.bucket);
    }

    Ok(())
}

fn confirm_pattern_delete(keys: &[String], yes: bool) -> anyhow::Result<()> {
    eprintln!("About to delete {} object(s):", keys.len());
    for key in keys {
        eprintln!("  {key}");
    }
    if yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("refusing to delete wildcard matches without a terminal; pass --yes to confirm");
    }
    eprint!("Proceed? [y/N] ");
    std::io::stderr()
        .flush()
        .context("failed to flush prompt")?;
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .context("failed to read confirmation")?;
    if !confirmation_accepted(&line) {
        bail!("aborted");
    }
    Ok(())
}

fn confirmation_accepted(answer: &str) -> bool {
    matches!(answer.trim(), "y" | "Y" | "yes" | "YES")
}

async fn delete_one(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    key: &str,
    verbose: bool,
) -> anyhow::Result<()> {
    match client.head_object().bucket(bucket).key(key).send().await {
        Ok(_) => {}
        Err(aws_sdk_s3::error::SdkError::ServiceError(error)) if error.err().is_not_found() => {
            let hint = shell_expansion_hint(key);
            bail!("file not found: s3://{bucket}/{key}{hint}");
        }
        Err(error) => {
            return Err(error).context(
                "head_object failed — check bucket, key, credentials, endpoint and network",
            );
        }
    }

    client
        .delete_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .context("delete_object failed — check bucket, key, credentials, endpoint and network")?;

    if verbose {
        eprintln!("Deleted s3://{bucket}/{key}");
    }
    println!("Deleted s3://{bucket}/{key}");
    Ok(())
}

async fn delete_batches(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    keys: &[String],
    verbose: bool,
) -> anyhow::Result<(usize, Vec<String>)> {
    let mut deleted = 0usize;
    let mut failures = Vec::new();

    for chunk in keys.chunks(DELETE_BATCH_SIZE) {
        let mut delete = Delete::builder();
        for key in chunk {
            let id = ObjectIdentifier::builder()
                .key(key)
                .build()
                .with_context(|| format!("invalid object key: {key}"))?;
            delete = delete.objects(id);
        }
        let delete = delete.build().context("failed to build delete request")?;

        let resp = client
            .delete_objects()
            .bucket(bucket)
            .delete(delete)
            .send()
            .await
            .context("delete_objects failed — check bucket, credentials, endpoint and network")?;

        let error_keys: HashSet<&str> = resp.errors().iter().filter_map(|err| err.key()).collect();
        for key in chunk {
            if error_keys.contains(key.as_str()) {
                continue;
            }
            if verbose {
                eprintln!("Deleted s3://{bucket}/{key}");
            }
            println!("Deleted s3://{bucket}/{key}");
            deleted += 1;
        }
        for err in resp.errors() {
            let key = err.key().unwrap_or("<no-key>");
            let message = err.message().unwrap_or("delete failed");
            failures.push(format!("{key}: {message}"));
        }
    }

    Ok((deleted, failures))
}

#[cfg(test)]
mod tests {
    use super::confirmation_accepted;

    #[test]
    fn accepts_yes_answers_only() {
        assert!(confirmation_accepted("y"));
        assert!(confirmation_accepted(" YES "));
        assert!(confirmation_accepted("yes"));
        assert!(!confirmation_accepted("n"));
        assert!(!confirmation_accepted(""));
        assert!(!confirmation_accepted("yep"));
    }
}
