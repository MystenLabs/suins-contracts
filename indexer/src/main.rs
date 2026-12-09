use anyhow::Context;
use clap::Parser;
use move_core_types::language_storage::StructTag;
use prometheus::Registry;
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
            ingestion: IngestionClientArgs {
                remote_store_url,
                remote_store_gcs,
                local_ingestion_path: None,
                rpc_api_url: None,
                rpc_username: None,
                rpc_password: None,
                ..Default::default()
            },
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
