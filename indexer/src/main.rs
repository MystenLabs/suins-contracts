use anyhow::Context;
use clap::Parser;
use move_core_types::language_storage::StructTag;
use prometheus::Registry;
use reqwest::header::{HeaderName, HeaderValue};
use std::net::SocketAddr;
use sui_indexer_alt_framework::ingestion::ingestion_client::IngestionClientArgs;
use sui_indexer_alt_framework::ingestion::streaming_client::StreamingClientArgs;
use sui_indexer_alt_framework::ingestion::{ClientArgs, IngestionConfig};
use sui_indexer_alt_framework::{Indexer, IndexerArgs};
use sui_indexer_alt_metrics::db::DbConnectionStatsCollector;
use sui_indexer_alt_metrics::{MetricsArgs, MetricsService};
use sui_pg_db::{Db, DbArgs};
use sui_types::base_types::SuiAddress;
use suins_indexer::handlers::domain_handler::DomainHandler;

use suins_indexer::MAINNET_REGISTRY_ID;
use suins_indexer::MIGRATIONS;
use url::Url;

#[derive(Parser)]
#[clap(rename_all = "kebab-case", author, version)]
struct Args {
    #[command(flatten)]
    db_args: DbArgs,
    #[command(flatten)]
    indexer_args: IndexerArgs,
    #[clap(env, long, default_value = "0.0.0.0:9184")]
    metrics_address: SocketAddr,
    #[clap(
        env,
        long,
        default_value = "postgres://postgres:postgrespw@localhost:5432/suins"
    )]
    database_url: Url,
    /// Checkpoint remote store URL.
    /// Mutually exclusive with remote_store_gcs.
    #[clap(env, long)]
    remote_store_url: Option<Url>,

    /// GCS bucket name for checkpoint access (preferred over remote_store_url for lower latency).
    /// Requires GKE Workload Identity for authentication.
    #[clap(env, long)]
    remote_store_gcs: Option<String>,

    /// GCP project to bill for reads from `remote_store_gcs`. Required when the bucket is
    /// requester-pays: it is sent as the `x-goog-user-project` header, without which GCS
    /// rejects every read with `UserProjectMissing`.
    #[clap(env, long, requires = "remote_store_gcs")]
    remote_store_gcs_project_id: Option<HeaderValue>,

    /// Optional registry table id override, defaulted to Sui mainnet name service registry table id.
    #[clap(env, long, default_value = MAINNET_REGISTRY_ID)]
    registry_id: SuiAddress,

    /// Optional subdomain wrapper type override, defaulted to Sui mainnet subdomain wrapper type.
    #[clap(env, long)]
    subdomain_wrapper_type: StructTag,

    /// Optional name record type override, defaulted to Sui mainnet name record type.
    #[clap(env, long)]
    name_record_type: StructTag,

    #[command(flatten)]
    streaming: StreamingClientArgs,
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    let _guard = telemetry_subscribers::TelemetryConfig::new()
        .with_env()
        .init();

    let Args {
        db_args,
        indexer_args,
        metrics_address,
        remote_store_url,
        remote_store_gcs,
        remote_store_gcs_project_id,
        database_url,
        registry_id,
        subdomain_wrapper_type,
        name_record_type,
        streaming,
    } = Args::parse();

    let registry = Registry::new_custom(Some("suins".into()), None)
        .context("Failed to create Prometheus registry.")?;
    let metrics = MetricsService::new(MetricsArgs { metrics_address }, registry.clone());

    // Prepare the store for the indexer
    let store = Db::for_write(database_url, db_args)
        .await
        .context("Failed to connect to database")?;

    store
        .run_migrations(Some(&MIGRATIONS))
        .await
        .context("Failed to run pending migrations")?;

    registry.register(Box::new(DbConnectionStatsCollector::new(
        Some("suins_indexer_db"),
        store.clone(),
    )))?;

    let mut indexer = Indexer::new(
        store,
        indexer_args,
        ClientArgs {
            ingestion: ingestion_client_args(
                remote_store_url,
                remote_store_gcs,
                remote_store_gcs_project_id,
            ),
            streaming,
        },
        IngestionConfig::default(),
        None,
        metrics.registry(),
    )
    .await?;

    let handler = DomainHandler::new(registry_id, subdomain_wrapper_type, name_record_type);

    indexer
        .concurrent_pipeline(handler, Default::default())
        .await?;

    let s_indexer = indexer.run().await?;
    let s_metrics = metrics.run().await?;

    s_indexer.attach(s_metrics).main().await?;
    Ok(())
}

/// Arguments for the client that fetches checkpoints from the remote store.
fn ingestion_client_args(
    remote_store_url: Option<Url>,
    remote_store_gcs: Option<String>,
    remote_store_gcs_project_id: Option<HeaderValue>,
) -> IngestionClientArgs {
    let remote_store_headers = remote_store_gcs_project_id
        .map(|project_id| (HeaderName::from_static("x-goog-user-project"), project_id))
        .into_iter()
        .collect();

    IngestionClientArgs {
        remote_store_url,
        remote_store_gcs,
        remote_store_headers,
        local_ingestion_path: None,
        rpc_api_url: None,
        rpc_username: None,
        rpc_password: None,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;
    use clap::CommandFactory;

    fn base_args() -> Vec<&'static str> {
        vec![
            "suins-indexer",
            "--subdomain-wrapper-type",
            "0x2::suins::SubDomainRegistration",
            "--name-record-type",
            "0x2::suins::NameRecord",
        ]
    }

    #[test]
    fn remote_store_gcs_leaves_remote_store_url_unset() {
        let mut argv = base_args();
        argv.extend(["--remote-store-gcs", "mysten-mainnet-checkpoints-use4"]);
        let args = Args::try_parse_from(argv).unwrap();
        assert_eq!(args.remote_store_url, None);
        assert_eq!(
            args.remote_store_gcs.as_deref(),
            Some("mysten-mainnet-checkpoints-use4")
        );
    }

    #[test]
    fn remote_store_url_can_be_configured_explicitly() {
        let mut argv = base_args();
        argv.extend(["--remote-store-url", "https://checkpoints.testnet.sui.io/"]);
        let args = Args::try_parse_from(argv).unwrap();
        assert_eq!(
            args.remote_store_url.as_ref().map(Url::as_str),
            Some("https://checkpoints.testnet.sui.io/")
        );
        assert_eq!(args.remote_store_gcs, None);
    }

    /// The ingestion client arguments the indexer builds from a command line.
    fn ingestion_args(remote_store_args: &[&'static str]) -> IngestionClientArgs {
        let mut argv = base_args();
        argv.extend(remote_store_args);
        let args = Args::try_parse_from(argv).unwrap();
        ingestion_client_args(
            args.remote_store_url,
            args.remote_store_gcs,
            args.remote_store_gcs_project_id,
        )
    }

    #[test]
    fn configured_remote_store_is_the_ingestion_source() {
        let gcs = ingestion_args(&["--remote-store-gcs", "mysten-mainnet-checkpoints-use4"]);
        assert_eq!(
            gcs.remote_store_gcs.as_deref(),
            Some("mysten-mainnet-checkpoints-use4")
        );
        assert_eq!(gcs.remote_store_url, None);

        let url = ingestion_args(&["--remote-store-url", "https://checkpoints.testnet.sui.io/"]);
        assert_eq!(
            url.remote_store_url.as_ref().map(Url::as_str),
            Some("https://checkpoints.testnet.sui.io/")
        );
        assert_eq!(url.remote_store_gcs, None);
    }

    /// GCS rejects reads from a requester-pays bucket with `400 UserProjectMissing` unless
    /// the request names the project to bill.
    #[test]
    fn gcs_project_id_is_sent_as_the_billing_project_header() {
        let ingestion = ingestion_args(&[
            "--remote-store-gcs",
            "mysten-mainnet-checkpoints-use4",
            "--remote-store-gcs-project-id",
            "billing-project",
        ]);
        assert_eq!(
            ingestion.remote_store_headers,
            vec![(
                HeaderName::from_static("x-goog-user-project"),
                HeaderValue::from_static("billing-project"),
            )]
        );
    }

    #[test]
    fn no_billing_project_header_is_sent_by_default() {
        let ingestion = ingestion_args(&["--remote-store-gcs", "mysten-mainnet-checkpoints-use4"]);
        assert_eq!(ingestion.remote_store_headers, vec![]);
    }

    #[test]
    fn gcs_project_id_requires_a_gcs_bucket() {
        let mut argv = base_args();
        argv.extend([
            "--remote-store-url",
            "https://checkpoints.mainnet.sui.io/",
            "--remote-store-gcs-project-id",
            "billing-project",
        ]);
        let error = Args::try_parse_from(argv)
            .err()
            .expect("a billing project without a GCS bucket must be rejected");
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    }

    /// The deployment sets the billing project through this variable.
    #[test]
    fn gcs_project_id_is_read_from_its_environment_variable() {
        let command = Args::command();
        let argument = command
            .get_arguments()
            .find(|argument| argument.get_long() == Some("remote-store-gcs-project-id"))
            .expect("--remote-store-gcs-project-id is defined");
        assert_eq!(
            argument.get_env().and_then(|name| name.to_str()),
            Some("REMOTE_STORE_GCS_PROJECT_ID")
        );
    }
}
