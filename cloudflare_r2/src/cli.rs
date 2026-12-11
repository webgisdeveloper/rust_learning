use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

/// Top-level CLI structure.
/// #[derive(Parser)] allows clap to generate the parsing logic automatically.
#[derive(Parser, Debug)]
#[command(
    name = "cloudflare-r2",
    version,
    about = "Upload, list, download, delete, stat and presign files on Cloudflare R2",
    arg_required_else_help = true // If no subcommand is provided, show help automatically.
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Enable verbose output.
    /// global=true makes this flag available for all subcommands.
    #[arg(short, long, global = true)]
    pub verbose: bool,
}

/// Defines the available subcommands for the tool.
#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Upload a file to R2
    Upload(UploadArgs),
    /// List objects in a bucket
    List(ListArgs),
    /// Download an object from a bucket
    Download(DownloadArgs),
    /// Delete an object from a bucket
    Delete(DeleteArgs),
    /// Show metadata for a single object (aliases: head, info)
    #[command(alias = "head", alias = "info")]
    Stat(StatArgs),
    /// Generate a presigned URL for a single object
    Presign(PresignArgs),
}

/// Shared arguments used by Upload, List and Download.
/// Using #[derive(Args)] allows us to "flatten" this struct into other argument structs.
#[derive(Args)]
pub struct R2Args {
    /// R2 bucket name. The `env` attribute tells clap to check
    /// the environment variable R2_BUCKET if the flag is not provided.
    #[arg(short, long, env = "R2_BUCKET")]
    pub bucket: String,

    /// Cloudflare Account ID.
    #[arg(long, env = "R2_ACCOUNT_ID")]
    pub account_id: Option<String>,

    /// Full R2 endpoint URL.
    #[arg(long, env = "R2_ENDPOINT")]
    pub endpoint: Option<String>,

    /// Access Key ID. `hide_env_values=true` prevents the secret from being
    /// printed in the --help output.
    #[arg(long, env = "R2_ACCESS_KEY_ID", hide_env_values = true)]
    pub access_key: String,

    /// Secret Access Key.
    #[arg(long, env = "R2_SECRET_ACCESS_KEY", hide_env_values = true)]
    pub secret_key: String,
}

impl std::fmt::Debug for R2Args {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("R2Args")
            .field("bucket", &self.bucket)
            .field("account_id", &self.account_id)
            .field("endpoint", &self.endpoint)
            .field("access_key", &self.access_key)
            .field("secret_key", &"<redacted>")
            .finish()
    }
}

#[derive(Args, Debug)]
pub struct UploadArgs {
    /// Compose shared R2 arguments into this struct.
    #[command(flatten)]
    pub r2: R2Args,

    /// Local file(s) to upload. Supports wildcards (e.g. "*.gif", "mm*.jpg").
    /// `*` does not match `/`; use `**/*.gif` to include subdirectories. Quote patterns so the shell does not expand them.
    /// Shell-expanded lists (e.g. upload *.gif without quotes) and quoted patterns (e.g. upload "*.gif") are both supported.
    #[arg(value_name = "FILE", required = true)]
    pub files: Vec<String>,

    /// Object key in bucket (defaults to filename). Cannot be used when uploading multiple files via wildcards; use --folder for a prefix instead.
    #[arg(short, long)]
    pub key: Option<String>,

    /// Optional folder/prefix to prepend to the object key (e.g. "my-new-folder" -> "my-new-folder/<key>").
    #[arg(long)]
    pub folder: Option<String>,

    /// Content-Type override (auto-detected if absent). Only valid when uploading a single file.
    #[arg(long)]
    pub content_type: Option<String>,

    /// Short description of the file to store in metadata.
    #[arg(short, long)]
    pub description: Option<String>,
}

#[derive(Args, Debug)]
pub struct ListArgs {
    /// Compose shared R2 arguments into this struct.
    #[command(flatten)]
    pub r2: R2Args,

    /// Only list keys with this prefix (e.g. "images/").
    #[arg(long)]
    pub prefix: Option<String>,

    /// Show detailed output (size, last modified).
    #[arg(short, long)]
    pub long: bool,
}

#[derive(Args, Debug)]
pub struct DownloadArgs {
    /// Compose shared R2 arguments into this struct.
    #[command(flatten)]
    pub r2: R2Args,

    /// Object key(s) in R2 to download. Supports wildcards (e.g. "*.gif", "images/*.jpg").
    /// `*` and `?` do not match `/`; use `**/*.jpg` to match across prefixes.
    /// Quote patterns so the shell does not expand them to local filenames.
    /// Multiple keys are saved by filename; two keys with the same filename are refused.
    #[arg(value_name = "KEY", required = true)]
    pub keys: Vec<String>,

    /// Local destination path. Defaults to the key's filename. When downloading multiple files via wildcards, this is treated as a directory (defaults to current dir).
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Overwrite the destination if it already exists.
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct DeleteArgs {
    /// Compose shared R2 arguments into this struct.
    #[command(flatten)]
    pub r2: R2Args,

    /// Object key(s) in R2 to delete. Supports wildcards (e.g. "*.gif", "images/*.jpg").
    /// `*` and `?` do not match `/`; use `**/*.jpg` to match across prefixes. `delete "*"` deletes only keys with no `/`.
    /// Quote patterns so the shell does not expand them to local filenames.
    /// Wildcard deletes print the resolved keys and prompt unless `--yes` is set.
    #[arg(value_name = "KEY", required = true)]
    pub keys: Vec<String>,

    /// Skip the confirmation prompt for wildcard deletes. Required when stdin is not a terminal.
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct StatArgs {
    /// Compose shared R2 arguments into this struct.
    #[command(flatten)]
    pub r2: R2Args,

    /// Object key in R2 to inspect.
    #[arg(value_name = "KEY")]
    pub key: String,

    /// Output machine-readable JSON instead of human-readable text.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct PresignArgs {
    /// Compose shared R2 arguments into this struct.
    #[command(flatten)]
    pub r2: R2Args,

    /// Object key in R2 to presign.
    #[arg(value_name = "KEY")]
    pub key: String,

    /// Expiry in seconds (1..604800, default 3600).
    #[arg(long, default_value_t = 3600, value_parser = clap::value_parser!(u64).range(1..=604800))]
    pub expires: u64,

    /// HTTP method to presign (get or put).
    #[arg(long, default_value = "get", value_parser = ["get", "put"])]
    pub method: String,

    /// Content-Type for PUT presigning (must match actual upload header).
    #[arg(long)]
    pub content_type: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_upload() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "upload",
            "./photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .expect("parse should succeed");

        // We use a 'let-else' statement here, a concise way to unwrap enum variants
        // while providing a fallback (panic in this case).
        let Commands::Upload(args) = cli.command else {
            panic!("expected upload");
        };
        assert_eq!(args.files, vec!["./photo.jpg".to_string()]);
        assert_eq!(args.r2.bucket, "my-bucket");
        assert_eq!(args.r2.account_id, Some("acc123".to_string()));
    }

    #[test]
    fn parses_upload_with_description() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "upload",
            "./photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "-d",
            "A test description",
        ])
        .expect("parse should succeed");

        let Commands::Upload(args) = cli.command else {
            panic!("expected upload");
        };
        assert_eq!(args.description, Some("A test description".to_string()));
    }

    #[test]
    fn parses_upload_with_wildcard_pattern() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "upload",
            "*.gif",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
        ])
        .expect("parse should succeed");
        let Commands::Upload(args) = cli.command else {
            panic!("expected upload");
        };
        assert_eq!(args.files, vec!["*.gif".to_string()]);
    }

    #[test]
    fn parses_upload_with_multiple_files() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "upload",
            "a.jpg",
            "b.jpg",
            "c.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
        ])
        .expect("parse should succeed");
        let Commands::Upload(args) = cli.command else {
            panic!("expected upload");
        };
        assert_eq!(
            args.files,
            vec![
                "a.jpg".to_string(),
                "b.jpg".to_string(),
                "c.jpg".to_string()
            ]
        );
    }

    #[test]
    fn parses_list_with_prefix_and_long() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "list",
            "--bucket",
            "my-bucket",
            "--prefix",
            "images/",
            "--long",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--endpoint",
            "https://custom.example.com",
        ])
        .expect("parse should succeed");

        let Commands::List(args) = cli.command else {
            panic!("expected list");
        };
        assert_eq!(args.r2.bucket, "my-bucket");
        assert_eq!(args.prefix, Some("images/".to_string()));
        assert!(args.long);
    }

    #[test]
    fn parses_download_with_output() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "download",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--output",
            "./local.jpg",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .expect("parse should succeed");

        let Commands::Download(args) = cli.command else {
            panic!("expected download");
        };
        assert_eq!(args.keys, vec!["images/photo.jpg".to_string()]);
        assert_eq!(args.output, Some(PathBuf::from("./local.jpg")));
        assert_eq!(args.r2.bucket, "my-bucket");
    }

    #[test]
    fn parses_download_with_wildcard() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "download",
            "*.gif",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
        ])
        .expect("parse should succeed");
        let Commands::Download(args) = cli.command else {
            panic!("expected download");
        };
        assert_eq!(args.keys, vec!["*.gif".to_string()]);
    }

    #[test]
    fn parses_download_with_multiple_keys() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "download",
            "a.jpg",
            "b.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
        ])
        .expect("parse should succeed");
        let Commands::Download(args) = cli.command else {
            panic!("expected download");
        };
        assert_eq!(args.keys, vec!["a.jpg".to_string(), "b.jpg".to_string()]);
    }

    #[test]
    fn parses_delete() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "delete",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .expect("parse should succeed");

        let Commands::Delete(args) = cli.command else {
            panic!("expected delete");
        };
        assert_eq!(args.keys, vec!["images/photo.jpg".to_string()]);
        assert_eq!(args.r2.bucket, "my-bucket");
    }

    #[test]
    fn parses_delete_with_wildcard() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "delete",
            "*.gif",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
        ])
        .expect("parse should succeed");
        let Commands::Delete(args) = cli.command else {
            panic!("expected delete");
        };
        assert_eq!(args.keys, vec!["*.gif".to_string()]);
    }

    #[test]
    fn parses_delete_with_multiple_keys() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "delete",
            "a.jpg",
            "b.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
        ])
        .expect("parse should succeed");
        let Commands::Delete(args) = cli.command else {
            panic!("expected delete");
        };
        assert_eq!(args.keys, vec!["a.jpg".to_string(), "b.jpg".to_string()]);
    }

    #[test]
    fn parses_stat() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "stat",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .expect("parse should succeed");

        let Commands::Stat(args) = cli.command else {
            panic!("expected stat");
        };
        assert_eq!(args.key, "images/photo.jpg");
        assert_eq!(args.r2.bucket, "my-bucket");
        assert!(!args.json);
    }

    #[test]
    fn parses_stat_json() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "stat",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--json",
        ])
        .expect("parse should succeed");

        let Commands::Stat(args) = cli.command else {
            panic!("expected stat");
        };
        assert!(args.json);
    }

    #[test]
    fn parses_stat_alias_head() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "head",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .expect("parse should succeed");

        let Commands::Stat(args) = cli.command else {
            panic!("expected stat via head alias");
        };
        assert_eq!(args.key, "images/photo.jpg");
    }

    #[test]
    fn parses_stat_alias_info() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "info",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .expect("parse should succeed");

        let Commands::Stat(args) = cli.command else {
            panic!("expected stat via info alias");
        };
        assert_eq!(args.key, "images/photo.jpg");
    }

    #[test]
    fn rejects_missing_subcommand() {
        let err = Cli::try_parse_from(["cloudflare_r2"]).unwrap_err();
        assert!(err.to_string().contains("Usage"));
    }

    #[test]
    fn rejects_stat_missing_key() {
        let err = Cli::try_parse_from([
            "cloudflare_r2",
            "stat",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .unwrap_err();
        assert!(err.to_string().contains("required"));
    }

    #[test]
    fn parses_presign() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "presign",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .expect("parse should succeed");
        let Commands::Presign(args) = cli.command else {
            panic!("expected presign");
        };
        assert_eq!(args.key, "images/photo.jpg");
        assert_eq!(args.expires, 3600);
        assert_eq!(args.method, "get");
    }

    #[test]
    fn parses_presign_put() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "presign",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--method",
            "put",
            "--content-type",
            "image/jpeg",
        ])
        .expect("parse should succeed");
        let Commands::Presign(args) = cli.command else {
            panic!("expected presign");
        };
        assert_eq!(args.method, "put");
        assert_eq!(args.content_type, Some("image/jpeg".to_string()));
    }

    #[test]
    fn parses_presign_expires() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "presign",
            "images/photo.jpg",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--expires",
            "600",
        ])
        .expect("parse should succeed");
        let Commands::Presign(args) = cli.command else {
            panic!("expected presign");
        };
        assert_eq!(args.expires, 600);
    }

    #[test]
    fn rejects_presign_missing_key() {
        let err = Cli::try_parse_from([
            "cloudflare_r2",
            "presign",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
            "--account-id",
            "acc123",
        ])
        .unwrap_err();
        assert!(err.to_string().contains("required"));
    }

    #[test]
    fn parses_delete_yes() {
        let cli = Cli::try_parse_from([
            "cloudflare_r2",
            "delete",
            "*.jpg",
            "--yes",
            "--bucket",
            "my-bucket",
            "--access-key",
            "ak",
            "--secret-key",
            "sk",
        ])
        .expect("parse should succeed");
        let Commands::Delete(args) = cli.command else {
            panic!("expected delete");
        };
        assert!(args.yes);
    }

    #[test]
    fn debug_redacts_secret_key() {
        let args = R2Args {
            bucket: "b".to_string(),
            account_id: None,
            endpoint: None,
            access_key: "ak".to_string(),
            secret_key: "super-secret".to_string(),
        };
        let rendered = format!("{args:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("super-secret"));
    }
}
