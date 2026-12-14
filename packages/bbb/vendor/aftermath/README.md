# Vendored Aftermath AMM interfaces

Copies of three packages from
[AftermathFinance/move-interfaces](https://github.com/AftermathFinance/move-interfaces)
at commit `82ec9858667343f35528f0e0ea7cd759249b2b18` (Apache-2.0), with the
published addresses updated. `suins_bbb` depends on them instead of the upstream
repository.

| Directory                 | Upstream path                         | Linked version | `published-at`                                                       |
| ------------------------- | ------------------------------------- | -------------- | -------------------------------------------------------------------- |
| `amm/`                    | `packages/amm/amm`                    | v6 (was v2)    | `0xe52057ba34734150ec14b6be4c7710a2ddf46dae5a962333617cf5cba8f8b9cf` |
| `amm-math/`               | `packages/amm/amm-math`               | v2 (was v1)    | `0xbc7b2c577ad9362fbb0dba397d17f3bcc81bf7aa916559f99a77eaee05d0947c` |
| `amm-protocol-fee-vault/` | `packages/amm/amm-protocol-fee-vault` | v2 (was v1)    | `0xaead64e3b3cc7972ba86396df07066c90176f42c6aea53b6df0d8ab11007ece2` |

## Why

Aftermath disables old AMM package versions when it upgrades. Every swap through a
disabled version aborts, so `suins_bbb` has to be upgraded to link the current one.
This has happened twice:

| Date       | Aftermath change                                           | `suins_bbb` affected | Abort in the old AMM version                  |
| ---------- | ---------------------------------------------------------- | -------------------- | --------------------------------------------- |
| 2026-11-13 | AMM v5, `PoolRegistry.protocol_version` raised from 2 to 4 | v3 (links AMM v2)    | 40 in `swap::assert_protocol_version`         |
| 2026-12-02 | AMM v6, `PoolRegistry.protocol_version` raised from 4 to 5 | v4 (links AMM v5)    | 63 in `pool_registry::assert_correct_package` |

The Move sources of `suins_bbb` do not change: the functions it calls have the same
signatures in every AMM version.

The upstream repository still declares AMM v2 in its `Move.toml`, and Sui (checked up
to 1.86.0) cannot override the published address of a dependency from the dependent
package. Vendoring is the only way to state the address in this repository.

`amm-math` and `amm-protocol-fee-vault` are vendored because AMM v6 links AMM math v2
and protocol fee vault v2. A package must link each transitive dependency at a version
no older than the one its dependencies link. Otherwise the upgrade aborts with
`PublishUpgradeDependencyDowngrade`.

## What differs from upstream

- `amm/Move.toml`: `published-at`.
- `amm-math/Move.toml`: `published-at`.
- `amm-protocol-fee-vault/Move.toml`: `published-at`, and `InsuranceFund`,
  `ReferralVault`, `Treasury` and `utilities` are git dependencies on the upstream
  repository instead of sibling directories.
- The `Move.lock` files are not copied.

Everything under `sources/` is identical to upstream.

## Checking the addresses

The addresses are the latest versions on mainnet of the packages whose original IDs
are in the `[addresses]` sections. AMM v6's own linkage table lists AMM math v2 and
protocol fee vault v2.

## Removing this

Once upstream declares the current addresses, point `amm` and `protocol_fee_vault` in
`../../Move.toml` back at the upstream repository and delete this directory.

After any later Aftermath AMM upgrade that raises the protocol version, update
`published-at` here to the versions the new AMM package links and upgrade `suins_bbb`
again.
