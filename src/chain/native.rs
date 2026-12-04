use std::collections::HashSet;
use std::env;

use async_trait::async_trait;
use lotus_core::{
    address::{Address, Network},
    hash::{Hash32, keyhash_program},
    schnorr::SecretKey,
    tx::{BranchWitness, CoinOutput, Input, InputAuth, OutPoint, Output, SigMode, Transaction},
};
use lotus_rpc::{RpcAuth, RpcClient, RpcError};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::PgPool;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    BroadcastStatus, Chain, ChainError, NetworkProfile, PaymentSnapshot, PreparedRefund,
    RefundInput, RefundLease,
};
use crate::{
    crypto::Keys,
    model::{MAX_ATOMS, PaymentOutput},
};

const ZERO_TOKEN: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const EXPLORER: &str = "v2/explorer/v1/";
const MAX_MEMPOOL_TRANSACTIONS: usize = 256;
const MAX_PAGE_COUNT: usize = 32;
const MIN_REFUND_FEE_ATOMS: u64 = 1_000;
const MAX_REFUND_PAYMENT_INPUTS: usize = 100;
const CHANGE_DUST_ATOMS: u64 = 546;
const COINBASE_MATURITY: i32 = 100;

pub struct NativeChain {
    pool: PgPool,
    keys: Keys,
    profile: &'static NetworkProfile,
    signing_chain: Hash32,
    http: Client,
    rpc: RpcClient,
    explorer: Url,
    checkpoint: String,
    confirmations: i32,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
struct View {
    chain_id: String,
    genesis: String,
    profile_id: String,
    service_epoch: String,
    generation: String,
    tip: String,
    height: String,
}

#[derive(Deserialize)]
struct Coverage {
    complete: bool,
    scope: String,
    from_height: String,
    through_height: String,
}

#[derive(Deserialize)]
struct Envelope<T> {
    api_version: String,
    snapshot_token: String,
    snapshot: View,
    coverage: Coverage,
    data: T,
}

#[derive(Deserialize)]
struct CheckpointBlock {
    block_id: String,
    height: String,
    status: String,
}

#[derive(Deserialize)]
struct BranchPage {
    items: Vec<BranchItem>,
    next_cursor: Option<String>,
    exhausted: bool,
}

#[derive(Deserialize)]
struct BranchItem {
    record: BranchRecord,
}

#[derive(Deserialize)]
struct BranchRecord {
    txid: String,
    out_idx: String,
    value: String,
    flags: String,
    token_id: String,
    has_token: bool,
    has_state: bool,
    is_burn: bool,
    branches: Vec<String>,
    paths: Vec<Vec<String>>,
    creation: Creation,
    spend: Option<Value>,
}

#[derive(Deserialize)]
struct Creation {
    height: String,
    tx_index: String,
}

struct Coin {
    payment: PaymentOutput,
    coinbase: bool,
    spent: bool,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Mempool {
    txids: Vec<String>,
    mempool_sequence: u64,
}

#[derive(Deserialize)]
struct NetworkInfo {
    networkactive: bool,
    connections: u64,
}

#[derive(Deserialize)]
struct ChainStatus {
    chain: String,
    initialblockdownload: bool,
}

#[derive(Deserialize)]
struct IndexedTransaction {
    txid: String,
    status: String,
    location: TransactionLocation,
}

#[derive(Deserialize)]
struct TransactionLocation {
    height: String,
    block_id: String,
}

fn from_env(name: &str) -> Result<String, ChainError> {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or(ChainError)
}

fn fixture_url(raw: &str) -> Result<Url, ChainError> {
    let url = Url::parse(raw).map_err(|_| ChainError)?;
    if url.scheme() != "http"
        || !matches!(
            url.host_str(),
            Some(
                "127.0.0.1"
                    | "localhost"
                    | "[::1]"
                    | "lotusd"
                    | "testnet-node"
                    | "host.docker.internal"
            )
        )
        || url.port().is_none()
        || url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ChainError);
    }
    Ok(url)
}

fn hash32(hex: &str) -> Result<Hash32, ChainError> {
    if hex.len() != 64 || hex.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(ChainError);
    }
    let mut hash = [0; 32];
    hex::decode_to_slice(hex, &mut hash).map_err(|_| ChainError)?;
    Ok(hash)
}

fn reverse_hash(hex: &str) -> Result<String, ChainError> {
    let mut hash = hash32(hex)?;
    hash.reverse();
    Ok(hex::encode(hash))
}

fn height(raw: &str) -> Result<i32, ChainError> {
    let value: i32 = raw.parse().map_err(|_| ChainError)?;
    if value < 0 || raw != value.to_string() {
        return Err(ChainError);
    }
    Ok(value)
}

impl View {
    fn height(&self) -> Result<i32, ChainError> {
        height(&self.height)
    }

    fn validate(&self, profile: &NetworkProfile) -> Result<(), ChainError> {
        if self.chain_id != profile.chain_id
            || self.genesis != profile.index_genesis
            || self.profile_id != profile.index_profile
            || self.service_epoch.is_empty()
            || self.generation.parse::<u64>().is_err()
        {
            return Err(ChainError);
        }
        hash32(&self.tip)?;
        self.height()?;
        Ok(())
    }
}

impl<T> Envelope<T> {
    fn validate(&self, profile: &NetworkProfile) -> Result<(), ChainError> {
        self.snapshot.validate(profile)?;
        if self.api_version != "1"
            || self.snapshot_token.is_empty()
            || self.snapshot_token.len() > 2048
            || !self.coverage.complete
            || self.coverage.scope != "canonical_confirmed"
            || self.coverage.from_height != "0"
            || self.coverage.through_height != self.snapshot.height
        {
            return Err(ChainError);
        }
        Ok(())
    }

    fn match_snapshot(
        &self,
        anchor: &Envelope<CheckpointBlock>,
        profile: &NetworkProfile,
    ) -> Result<(), ChainError> {
        self.validate(profile)?;
        if self.snapshot != anchor.snapshot || self.snapshot_token != anchor.snapshot_token {
            return Err(ChainError);
        }
        Ok(())
    }
}

fn chain_address(value: &str, network: Network) -> Result<Address, ChainError> {
    Address::decode(value)
        .ok()
        .filter(|address| address.network == network && address.encode() == value)
        .ok_or(ChainError)
}

impl NativeChain {
    pub async fn from_env(
        pool: PgPool,
        keys: Keys,
        profile: &'static NetworkProfile,
        confirmations: i32,
    ) -> Result<Self, ChainError> {
        let testnet = profile.address_network == Network::Testnet;
        let (rpc_name, chronik_name, user_name, pass_name) = if testnet {
            (
                "LOTUS_TESTNET_RPC_URL",
                "LOTUS_TESTNET_CHRONIK_URL",
                "LOTUS_TESTNET_RPC_USER",
                "LOTUS_TESTNET_RPC_PASSWORD",
            )
        } else {
            (
                "LOTUS_REGTEST_RPC_URL",
                "LOTUS_REGTEST_CHRONIK_URL",
                "LOTUS_REGTEST_RPC_USER",
                "LOTUS_REGTEST_RPC_PASSWORD",
            )
        };
        let rpc_url = fixture_url(&from_env(rpc_name)?)?;
        let explorer = fixture_url(&from_env(chronik_name)?)?;
        let checkpoint = match profile.checkpoint {
            Some(value) => value.to_owned(),
            None => from_env("LOTUS_REGTEST_BLOCK_ONE")?,
        };
        let signing_chain = hash32(profile.chain_id)?;
        hash32(&checkpoint)?;
        if confirmations < 1 || checkpoint == profile.rpc_genesis {
            return Err(ChainError);
        }
        // Neither RPC credentials nor indexed observations may cross a redirect boundary.
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .map_err(|_| ChainError)?;
        let rpc = RpcClient::with_client(
            rpc_url.as_str(),
            RpcAuth::UserPass {
                username: from_env(user_name)?,
                password: from_env(pass_name)?,
            },
            http.clone(),
        );
        let node = Self {
            pool,
            keys,
            profile,
            signing_chain,
            http,
            rpc,
            explorer,
            checkpoint,
            confirmations,
        };
        let anchor = node.anchor().await?;
        node.check_tip(&anchor).await?;
        Ok(node)
    }

    fn secret(&self, purpose: &[u8]) -> Result<SecretKey, ChainError> {
        let secret = Zeroizing::new(self.keys.address_key(purpose));
        SecretKey::from_bytes(*secret).map_err(|_| ChainError)
    }

    fn reserve_secret(&self) -> Result<SecretKey, ChainError> {
        self.secret(if self.profile.address_network == Network::Testnet {
            b"current-lotus-testnet/refund-reserve"
        } else {
            b"current-lotus-regtest/refund-reserve"
        })
    }

    pub fn reserve_address(&self) -> Result<String, ChainError> {
        let secret = self.reserve_secret()?;
        Ok(
            Address::from_xonly_pubkey(self.profile.address_network, &secret.xonly_public_key().0)
                .encode(),
        )
    }

    fn order_secret(&self, order: Uuid) -> Result<SecretKey, ChainError> {
        if self.profile.address_network == Network::Testnet {
            return self
                .secret(&[b"current-lotus-testnet/order/".as_slice(), order.as_bytes()].concat());
        }
        self.secret(order.as_bytes())
    }

    fn wire_or_rpc_hash(&self, value: &str) -> Result<String, ChainError> {
        if self.profile.address_network == Network::Testnet {
            hash32(value)?;
            return Ok(value.to_owned());
        }
        reverse_hash(value)
    }

    async fn rpc<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T, ChainError> {
        self.rpc.call(method, params).await.map_err(|_| ChainError)
    }

    async fn route(
        &self,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Result<reqwest::Response, ChainError> {
        let mut url = self
            .explorer
            .join(&format!("{EXPLORER}{path}"))
            .map_err(|_| ChainError)?;
        if let Some(token) = token {
            url.query_pairs_mut().append_pair("snapshot_token", token);
        }
        let request = match body {
            Some(body) => self.http.post(url).json(&body),
            None => self.http.get(url),
        };
        request.send().await.map_err(|_| ChainError)
    }

    async fn anchor(&self) -> Result<Envelope<CheckpointBlock>, ChainError> {
        let (network, genesis, checkpoint) = tokio::try_join!(
            self.rpc::<NetworkInfo>("getnetworkinfo", json!([])),
            self.rpc::<String>("getblockhash", json!([0])),
            self.rpc::<String>("getblockhash", json!([1])),
        )?;
        let testnet = self.profile.address_network == Network::Testnet;
        if network.networkactive != testnet
            || (network.connections > 0) != testnet
            || genesis != self.profile.rpc_genesis
            || checkpoint != self.checkpoint
        {
            return Err(ChainError);
        }
        if testnet {
            let status: ChainStatus = self.rpc("getblockchaininfo", json!([])).await?;
            if status.chain != "test" || status.initialblockdownload {
                return Err(ChainError);
            }
        }
        let anchor: Envelope<CheckpointBlock> = self
            .route("blocks/by-height/1", None, None)
            .await?
            .error_for_status()
            .map_err(|_| ChainError)?
            .json()
            .await
            .map_err(|_| ChainError)?;
        anchor.validate(self.profile)?;
        if anchor.snapshot.height()? < 1
            || anchor.data.height != "1"
            || anchor.data.status != "confirmed"
            || self.wire_or_rpc_hash(&anchor.data.block_id)? != self.checkpoint
        {
            return Err(ChainError);
        }
        Ok(anchor)
    }

    async fn check_tip(&self, anchor: &Envelope<CheckpointBlock>) -> Result<(), ChainError> {
        let rpc_tip: String = self.rpc("getbestblockhash", json!([])).await?;
        if self.wire_or_rpc_hash(&anchor.snapshot.tip)? != rpc_tip {
            return Err(ChainError);
        }
        Ok(())
    }

    async fn indexed_coins(
        &self,
        root: &Hash32,
        unspent_only: bool,
        anchor: &Envelope<CheckpointBlock>,
    ) -> Result<Vec<Coin>, ChainError> {
        let root = hex::encode(root);
        let tip_height = anchor.snapshot.height()?;
        let mut cursors = HashSet::new();
        let mut seen = HashSet::new();
        let mut coins = Vec::new();
        let mut cursor: Option<String> = None;
        let route = if unspent_only {
            "branches/utxos"
        } else {
            "branches/outputs"
        };
        for _ in 0..MAX_PAGE_COUNT {
            let mut body = json!({"any_branch": [&root], "page_size": "100"});
            if let Some(cursor) = cursor.as_ref() {
                body["cursor"] = json!(cursor);
            }
            let page: Envelope<BranchPage> = self
                .route(route, Some(&anchor.snapshot_token), Some(body))
                .await?
                .error_for_status()
                .map_err(|_| ChainError)?
                .json()
                .await
                .map_err(|_| ChainError)?;
            page.match_snapshot(anchor, self.profile)?;
            for BranchItem { record } in page.data.items {
                if record.flags != "0"
                    || record.token_id != ZERO_TOKEN
                    || record.has_token
                    || record.has_state
                    || record.is_burn
                    || record.branches.as_slice() != [root.as_str()]
                    || record.paths != [vec!["0"]]
                {
                    continue;
                }
                let block_height = height(&record.creation.height)?;
                let tx_index = height(&record.creation.tx_index)?;
                if block_height > tip_height {
                    return Err(ChainError);
                }
                let payment = PaymentOutput {
                    txid: record.txid,
                    vout: height(&record.out_idx)?,
                    atoms: record.value.parse().map_err(|_| ChainError)?,
                    confirmations: tip_height - block_height + 1,
                    canonical: true,
                };
                let spent = record.spend.is_some();
                if !payment.valid()
                    || !seen.insert((payment.txid.clone(), payment.vout))
                    || (unspent_only && spent)
                {
                    return Err(ChainError);
                }
                coins.push(Coin {
                    payment,
                    coinbase: tx_index == 0,
                    spent,
                });
            }
            match (page.data.exhausted, page.data.next_cursor) {
                (true, None) => return Ok(coins),
                (false, Some(next))
                    if !next.is_empty() && next.len() <= 2048 && cursors.insert(next.clone()) =>
                {
                    cursor = Some(next);
                }
                _ => return Err(ChainError),
            }
        }
        Err(ChainError)
    }

    async fn provisional(&self, root: &Hash32) -> Result<Vec<PaymentOutput>, ChainError> {
        let mempool: Mempool = self.rpc("getrawmempool", json!([false, true])).await?;
        if mempool.txids.len() > MAX_MEMPOOL_TRANSACTIONS {
            return Err(ChainError);
        }
        let mut payments = Vec::new();
        for rpc_txid in &mempool.txids {
            let txid = self.wire_or_rpc_hash(rpc_txid)?;
            let hex: String = self
                .rpc("getrawtransaction", json!([rpc_txid, false]))
                .await?;
            let begins_with_v7 = hex.as_bytes().starts_with(b"07000000");
            if !begins_with_v7 {
                continue;
            }
            let data = hex::decode(hex).map_err(|_| ChainError)?;
            let payment = Transaction::decode(&data).map_err(|_| ChainError)?;
            if hex::encode(payment.txid(&self.signing_chain).map_err(|_| ChainError)?) != txid {
                return Err(ChainError);
            }
            for (vout, output) in payment.outputs.iter().enumerate() {
                if *output == Output::native_payment(output.value, *root) {
                    let payment = PaymentOutput {
                        txid: txid.clone(),
                        vout: i32::try_from(vout).map_err(|_| ChainError)?,
                        atoms: i64::try_from(output.value).map_err(|_| ChainError)?,
                        confirmations: 0,
                        canonical: true,
                    };
                    if !payment.valid() {
                        return Err(ChainError);
                    }
                    payments.push(payment);
                }
            }
        }
        let end: Mempool = self.rpc("getrawmempool", json!([false, true])).await?;
        if mempool != end {
            return Err(ChainError);
        }
        Ok(payments)
    }

    async fn indexed_refund(
        &self,
        txid: &str,
        anchor: &Envelope<CheckpointBlock>,
    ) -> Result<Option<i32>, ChainError> {
        let response = self
            .route(
                &format!("transactions/by-id/{txid}"),
                Some(&anchor.snapshot_token),
                None,
            )
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            #[derive(Deserialize)]
            struct Missing {
                api_version: String,
                snapshot: View,
                error: MissingError,
            }
            #[derive(Deserialize)]
            struct MissingError {
                code: String,
            }
            let missing: Missing = response.json().await.map_err(|_| ChainError)?;
            if missing.api_version == "1"
                && missing.snapshot == anchor.snapshot
                && missing.error.code == "not_in_covered_chain"
            {
                return Ok(None);
            }
            return Err(ChainError);
        }
        let result: Envelope<IndexedTransaction> = response
            .error_for_status()
            .map_err(|_| ChainError)?
            .json()
            .await
            .map_err(|_| ChainError)?;
        result.match_snapshot(anchor, self.profile)?;
        let block_height = height(&result.data.location.height)?;
        let tip = anchor.snapshot.height()?;
        hash32(&result.data.location.block_id)?;
        if result.data.txid != txid || result.data.status != "confirmed" || block_height > tip {
            return Err(ChainError);
        }
        Ok(Some(tip - block_height + 1))
    }

    async fn reserve(
        &self,
        lease: RefundLease,
        coins: Vec<Coin>,
        fee: u64,
    ) -> Result<PaymentOutput, ChainError> {
        let mut transaction = self.pool.begin().await.map_err(|_| ChainError)?;
        // Give all shop instances the same scheduler lock over the one on-chain reserve.
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(0x4c4f545553524644_i64)
            .execute(&mut *transaction)
            .await
            .map_err(|_| ChainError)?;
        let job = lease.job;
        let live_lease = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM refund_jobs WHERE id=$1 AND lease=$2 AND
             lease_until>clock_timestamp() AND payload IS NULL AND broadcast_id IS NULL FOR UPDATE",
        )
        .bind(job)
        .bind(lease.token)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|_| ChainError)?;
        if live_lease.is_none() {
            return Err(ChainError);
        }

        let existing: Option<(String, i32)> =
            sqlx::query_as("SELECT txid, vout FROM refund_fee_reservations WHERE job_id = $1")
                .bind(job)
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|_| ChainError)?;
        let usable = |coin: &Coin| {
            !coin.spent
                && coin.payment.confirmations >= self.confirmations
                && (!coin.coinbase || coin.payment.confirmations > COINBASE_MATURITY)
                && u64::try_from(coin.payment.atoms).is_ok_and(|amount| amount >= fee)
        };
        if let Some((txid, vout)) = existing {
            if let Some(coin) = coins
                .iter()
                .find(|coin| usable(coin) && coin.payment.txid == txid && coin.payment.vout == vout)
            {
                transaction.commit().await.map_err(|_| ChainError)?;
                return Ok(coin.payment.clone());
            }
            // An orphaned fee input can be replaced only while the job is unsigned.
            sqlx::query("DELETE FROM refund_fee_reservations WHERE job_id=$1")
                .bind(job)
                .execute(&mut *transaction)
                .await
                .map_err(|_| ChainError)?;
        }
        for coin in coins.into_iter().filter(usable) {
            let reservation = sqlx::query(
                "INSERT INTO refund_fee_reservations (job_id, txid, vout) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(job)
            .bind(&coin.payment.txid)
            .bind(coin.payment.vout)
            .execute(&mut *transaction)
            .await
            .map_err(|_| ChainError)?;
            if reservation.rows_affected() == 1 {
                transaction.commit().await.map_err(|_| ChainError)?;
                return Ok(coin.payment);
            }
        }
        Err(ChainError)
    }
}

struct RefundSpend<'a> {
    input: Input,
    branch_root: Hash32,
    amount: u64,
    key: &'a SecretKey,
}

impl<'a> RefundSpend<'a> {
    fn new(txid: &str, vout: i32, atoms: i64, key: &'a SecretKey) -> Result<Self, ChainError> {
        let public_key = key.xonly_public_key().0;
        let address = Address::from_xonly_pubkey(Network::Regtest, &public_key);
        Ok(Self {
            input: Input {
                prev_out: OutPoint {
                    txid: hash32(txid)?,
                    index: u32::try_from(vout).map_err(|_| ChainError)?,
                },
                sequence: u32::MAX,
                auth: InputAuth::Spend {
                    path_index: 0,
                    witnesses: vec![BranchWitness {
                        script: keyhash_program(&address.payload).to_vec(),
                        siblings: Vec::new(),
                        args: vec![vec![0; 64], public_key.to_vec()],
                    }],
                },
            },
            branch_root: address.branch_root(),
            amount: u64::try_from(atoms).map_err(|_| ChainError)?,
            key,
        })
    }

    fn previous_output(&self) -> CoinOutput {
        CoinOutput::Native(Output::native_payment(self.amount, self.branch_root))
    }
}

fn refund_fee(spend: &RefundSpend<'_>, total_inputs: usize) -> Result<u64, ChainError> {
    let mut input = Vec::new();
    spend.input.encode_full(&mut input);
    let output = Output::native_payment(1, spend.branch_root)
        .encode_to_vec()
        .map_err(|_| ChainError)?;
    // The admitted lab uses at least one atom per serialized byte. Size includes
    // the reserve keyhash spend and up to two outputs, including merchant change.
    let size = 16 + input.len() * total_inputs + output.len() * 2;
    Ok(MIN_REFUND_FEE_ATOMS.max(size as u64))
}

fn sign_refund(
    payments: Vec<RefundSpend<'_>>,
    reserve: RefundSpend<'_>,
    recipient: &Address,
    atoms: u64,
    chain_id: &Hash32,
) -> Result<PreparedRefund, ChainError> {
    let authorized = payments.iter().try_fold(0_u64, |amount, spend| {
        amount.checked_add(spend.amount).ok_or(ChainError)
    })?;
    let fee = refund_fee(&reserve, payments.len() + 1)?;
    if authorized < atoms || reserve.amount < fee {
        return Err(ChainError);
    }
    let merchant_principal = authorized - atoms;
    let change = merchant_principal
        .checked_add(reserve.amount - fee)
        .filter(|amount| *amount <= MAX_ATOMS as u64)
        .ok_or(ChainError)?;
    // Never burn merchant principal to eliminate a dust change output.
    if merchant_principal > 0 && change < CHANGE_DUST_ATOMS {
        return Err(ChainError);
    }
    let change_root = reserve.branch_root;
    let spends: Vec<_> = payments.into_iter().chain([reserve]).collect();
    let mut transaction = Transaction {
        version: 7,
        lock: 0,
        inputs: spends.iter().map(|spend| spend.input.clone()).collect(),
        outputs: vec![Output::native_payment(atoms, recipient.branch_root())],
    };
    if change >= CHANGE_DUST_ATOMS {
        transaction
            .outputs
            .push(Output::native_payment(change, change_root));
    }
    let coins: Vec<_> = spends
        .iter()
        .map(|spend| Some(spend.previous_output()))
        .collect();
    for (index, spend) in spends.iter().enumerate() {
        let message = transaction
            .signature_message(
                chain_id,
                SigMode::Full,
                index,
                0,
                &spend.branch_root,
                &coins,
            )
            .map_err(|_| ChainError)?;
        let signature = spend.key.sign(&message).map_err(|_| ChainError)?;
        let InputAuth::Spend { witnesses, .. } = &mut transaction.inputs[index].auth else {
            return Err(ChainError);
        };
        witnesses[0].args[0] = signature.to_vec();
    }
    Ok(PreparedRefund {
        txid: hex::encode(transaction.txid(chain_id).map_err(|_| ChainError)?),
        payload: transaction.encode().map_err(|_| ChainError)?,
    })
}

#[async_trait]
impl Chain for NativeChain {
    fn profile(&self) -> &'static NetworkProfile {
        self.profile
    }

    fn address(&self, order: Uuid) -> Result<String, ChainError> {
        let secret = self.order_secret(order)?;
        Ok(
            Address::from_xonly_pubkey(self.profile.address_network, &secret.xonly_public_key().0)
                .encode(),
        )
    }

    async fn outputs(&self, address: &str) -> Result<PaymentSnapshot, ChainError> {
        let root = chain_address(address, self.profile.address_network)?.branch_root();
        let anchor = self.anchor().await?;
        let scan_mempool = async {
            if self.profile.address_network == Network::Testnet {
                let timeout = std::time::Duration::from_secs(3);
                return Ok(tokio::time::timeout(timeout, self.provisional(&root))
                    .await
                    .ok()
                    .and_then(Result::ok));
            }
            self.provisional(&root).await.map(Some)
        };
        let (indexed, provisional) =
            tokio::try_join!(self.indexed_coins(&root, false, &anchor), scan_mempool)?;
        let mut outputs: Vec<PaymentOutput> = indexed
            .into_iter()
            .filter(|coin| !coin.coinbase || coin.payment.confirmations > COINBASE_MATURITY)
            .map(|coin| coin.payment)
            .collect();
        let keys: HashSet<_> = outputs
            .iter()
            .map(|payment| (payment.txid.clone(), payment.vout))
            .collect();
        let mempool_complete = provisional.is_some();
        outputs.extend(
            provisional
                .unwrap_or_default()
                .into_iter()
                .filter(|payment| !keys.contains(&(payment.txid.clone(), payment.vout))),
        );
        self.check_tip(&anchor).await?;
        Ok(PaymentSnapshot {
            outputs,
            mempool_complete,
        })
    }

    async fn prepare_refund(
        &self,
        lease: RefundLease,
        order: Uuid,
        from: &str,
        to: &str,
        atoms: i64,
        inputs: &[RefundInput],
    ) -> Result<PreparedRefund, ChainError> {
        let order_address = chain_address(from, self.profile.address_network)?;
        let recipient = chain_address(to, self.profile.address_network)?;
        if from != self.address(order)?
            || !(1..=MAX_ATOMS).contains(&atoms)
            || inputs.is_empty()
            || inputs.len() > MAX_REFUND_PAYMENT_INPUTS
            || recipient.branch_root() == order_address.branch_root()
        {
            return Err(ChainError);
        }
        let anchor = self.anchor().await?;
        let order_coins = self
            .indexed_coins(&order_address.branch_root(), true, &anchor)
            .await?;
        let order_key = self.order_secret(order)?;
        let mut referenced = HashSet::new();
        let mut payments = Vec::with_capacity(inputs.len());
        let mut authorized = 0_i64;
        for input in inputs {
            if !referenced.insert((&input.txid, input.vout))
                || !order_coins.iter().any(|coin| {
                    !coin.spent
                        && coin.payment.txid == input.txid
                        && coin.payment.vout == input.vout
                        && coin.payment.atoms == input.atoms
                        && coin.payment.confirmations >= self.confirmations
                        && (!coin.coinbase || coin.payment.confirmations > COINBASE_MATURITY)
                })
            {
                return Err(ChainError);
            }
            authorized = authorized.checked_add(input.atoms).ok_or(ChainError)?;
            payments.push(RefundSpend::new(
                &input.txid,
                input.vout,
                input.atoms,
                &order_key,
            )?);
        }
        if authorized < atoms {
            return Err(ChainError);
        }
        let fee = refund_fee(&payments[0], payments.len() + 1)?;
        let principal = (authorized - atoms) as u64;
        let minimum_reserve = fee
            + if principal > 0 {
                CHANGE_DUST_ATOMS.saturating_sub(principal)
            } else {
                0
            };
        let reserve_coins = self
            .indexed_coins(
                &chain_address(&self.reserve_address()?, self.profile.address_network)?
                    .branch_root(),
                true,
                &anchor,
            )
            .await?;
        self.check_tip(&anchor).await?;
        let reserved = self.reserve(lease, reserve_coins, minimum_reserve).await?;
        let reserve_key = self.reserve_secret()?;
        let reserve =
            RefundSpend::new(&reserved.txid, reserved.vout, reserved.atoms, &reserve_key)?;
        sign_refund(
            payments,
            reserve,
            &recipient,
            atoms as u64,
            &self.signing_chain,
        )
    }

    async fn broadcast_refund(
        &self,
        refund: &PreparedRefund,
    ) -> Result<BroadcastStatus, ChainError> {
        let transaction = Transaction::decode(&refund.payload).map_err(|_| ChainError)?;
        if hex::encode(
            transaction
                .txid(&self.signing_chain)
                .map_err(|_| ChainError)?,
        ) != refund.txid
        {
            return Err(ChainError);
        }
        let anchor = self.anchor().await?;
        let confirmed = self.indexed_refund(&refund.txid, &anchor).await?;
        self.check_tip(&anchor).await?;
        if let Some(confirmations) = confirmed {
            return Ok(if confirmations >= self.confirmations {
                BroadcastStatus::Confirmed
            } else {
                BroadcastStatus::Pending
            });
        }
        let rpc_txid = self.wire_or_rpc_hash(&refund.txid)?;
        match self
            .rpc
            .call::<Value>("getmempoolentry", json!([&rpc_txid]))
            .await
        {
            Ok(_) => return Ok(BroadcastStatus::Pending),
            Err(RpcError::Rpc { code: -5, .. }) => {}
            Err(_) => return Err(ChainError),
        }
        let accepted: String = self
            .rpc("sendrawtransaction", json!([hex::encode(&refund.payload)]))
            .await?;
        if accepted != rpc_txid {
            return Err(ChainError);
        }
        Ok(BroadcastStatus::Pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{REGTEST, TESTNET};
    const CHAIN_ID: Hash32 = [0; 32];
    use crate::{
        chain::mock::MockChain,
        model::{Category, Target},
        oracle::FixedOracle,
        providers::Providers,
        store::Store,
    };
    use lotus_core::schnorr::XOnlyPublicKey;
    use std::sync::Arc;

    #[sqlx::test]
    async fn stale_refund_worker_cannot_replace_its_successors_fee_coin(pool: PgPool) {
        let keys = Keys::new(&[12; 32]);
        let store = Store {
            providers: Arc::new(Providers::mock(&pool)),
            chain: Arc::new(MockChain::new(pool.clone(), keys.clone())),
            pool: pool.clone(),
            keys: keys.clone(),
            oracle: Arc::new(FixedOracle("0.25".into())),
            confirmations: 1,
        };
        let target = Target {
            category: Category::Airtime,
            country: "ZW".into(),
            account: Some("+263771234567".into()),
        };
        let offer = store.offers(&target).await.unwrap().remove(0);
        store
            .create(
                &Uuid::new_v4().to_string(),
                target,
                &offer.id,
                &Address::from_branch_root(Network::Regtest, [11; 32]).encode(),
                0,
            )
            .await
            .unwrap();
        let endpoint = "http://127.0.0.1:1";
        let http = Client::new();
        let chain = NativeChain {
            pool: pool.clone(),
            keys,
            profile: &REGTEST,
            signing_chain: CHAIN_ID,
            rpc: RpcClient::with_client(endpoint, RpcAuth::None, http.clone()),
            explorer: Url::parse(endpoint).unwrap(),
            http,
            checkpoint: String::new(),
            confirmations: 1,
        };
        let original = RefundLease {
            job: Uuid::new_v4(),
            token: Uuid::new_v4(),
        };
        let successor = RefundLease {
            job: original.job,
            token: Uuid::new_v4(),
        };
        sqlx::query(
            "INSERT INTO refund_jobs (id, order_id, atoms, lease, lease_until)
             SELECT $1, id, 1000, $2, clock_timestamp() + interval '1 minute' FROM orders",
        )
        .bind(original.job)
        .bind(original.token)
        .execute(&pool)
        .await
        .unwrap();
        let coin = |tag| Coin {
            payment: PaymentOutput {
                txid: hex::encode([tag; 32]),
                vout: 0,
                atoms: 2_000,
                confirmations: 3,
                canonical: true,
            },
            coinbase: false,
            spent: false,
        };
        chain.reserve(original, vec![coin(1)], 1_000).await.unwrap();
        sqlx::query("UPDATE refund_jobs SET lease_until=clock_timestamp() WHERE id=$1")
            .bind(original.job)
            .execute(&pool)
            .await
            .unwrap();
        assert!(chain.reserve(original, vec![coin(2)], 1_000).await.is_err());
        sqlx::query(
            "UPDATE refund_jobs SET lease=$2, lease_until=clock_timestamp() + interval '1 minute'
             WHERE id=$1",
        )
        .bind(successor.job)
        .bind(successor.token)
        .execute(&pool)
        .await
        .unwrap();
        let current = chain
            .reserve(successor, vec![coin(2)], 1_000)
            .await
            .unwrap();
        assert!(chain.reserve(original, vec![coin(1)], 1_000).await.is_err());
        let persisted: String =
            sqlx::query_scalar("SELECT txid FROM refund_fee_reservations WHERE job_id=$1")
                .bind(successor.job)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(current.txid, coin(2).payment.txid);
        assert_eq!(persisted, current.txid);
    }

    #[test]
    fn fixture_origins_exclude_network_and_redirect_inputs() {
        assert!(fixture_url("http://127.0.0.1:42457").is_ok());
        assert!(fixture_url("http://lotusd:12604").is_ok());
        assert!(fixture_url("http://host.docker.internal:42457").is_ok());
        for url in [
            "https://example.com:42457",
            "http://lotusd",
            "http://lotusd:12604/p",
            "http://evil@lotusd:12604",
            "http://lotusd:12604/?next=other",
        ] {
            assert!(fixture_url(url).is_err(), "{url}");
        }
        assert_eq!(
            reverse_hash(REGTEST.rpc_genesis).unwrap(),
            REGTEST.index_genesis
        );
    }

    #[test]
    fn refund_spends_the_order_and_a_fee_only_input_with_exact_change() {
        let order_key = SecretKey::from_bytes([1; 32]).unwrap();
        let reserve_key = SecretKey::from_bytes([2; 32]).unwrap();
        let payer = Address::from_xonly_pubkey(
            Network::Regtest,
            &SecretKey::from_bytes([3; 32]).unwrap().xonly_public_key().0,
        );
        let order = || RefundSpend::new(&"22".repeat(32), 1, 1_500_001, &order_key).unwrap();
        let reserve = || RefundSpend::new(&"33".repeat(32), 2, 2_000, &reserve_key).unwrap();
        let signed = sign_refund(vec![order()], reserve(), &payer, 1_200_001, &CHAIN_ID).unwrap();
        let retry = sign_refund(vec![order()], reserve(), &payer, 1_200_001, &CHAIN_ID).unwrap();
        assert_eq!(retry.txid, signed.txid);
        assert_eq!(retry.payload, signed.payload);
        let tx = Transaction::decode(&signed.payload).unwrap();
        assert_eq!(
            tx.outputs[0],
            Output::native_payment(1_200_001, payer.branch_root())
        );
        assert_eq!(
            tx.outputs[1],
            Output::native_payment(301_000, reserve().branch_root)
        );
        let previous = [
            Some(order().previous_output()),
            Some(reserve().previous_output()),
        ];
        for (index, expected) in [order(), reserve()].iter().enumerate() {
            assert_eq!(tx.inputs[index].prev_out, expected.input.prev_out);
            let message = tx
                .signature_message(
                    &CHAIN_ID,
                    SigMode::Full,
                    index,
                    0,
                    &expected.branch_root,
                    &previous,
                )
                .unwrap();
            let InputAuth::Spend { ref witnesses, .. } = tx.inputs[index].auth else {
                panic!("expected a keyhash spend");
            };
            let signature: [u8; 64] = witnesses[0].args[0].as_slice().try_into().unwrap();
            let public_key: [u8; 32] = witnesses[0].args[1].as_slice().try_into().unwrap();
            XOnlyPublicKey(public_key)
                .verify(&message, &signature)
                .unwrap();
        }
        let full = Transaction::decode(
            &sign_refund(vec![order()], reserve(), &payer, 1_500_001, &CHAIN_ID)
                .unwrap()
                .payload,
        )
        .unwrap();
        assert_eq!(full.outputs[0].value, 1_500_001);
        assert_eq!(full.outputs[1].value, 1_000);
        assert!(refund_fee(&reserve(), 101).unwrap() > 1_000);
    }

    #[tokio::test]
    async fn native_observation_counts_wire_ids_and_fails_closed_on_tip_disagreement() {
        assert_native_observation(&REGTEST).await;
        assert_native_observation(&TESTNET).await;
    }

    async fn assert_native_observation(profile: &'static NetworkProfile) {
        use axum::{
            Json, Router,
            routing::{get, post},
        };
        use sqlx::postgres::PgPoolOptions;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let testnet = profile.address_network == Network::Testnet;
        let chain_id = hash32(profile.chain_id).unwrap();
        let rpc_hash = |value: &str| {
            if testnet {
                value.to_owned()
            } else {
                reverse_hash(value).unwrap()
            }
        };
        let keys = Keys::new(&[4; 32]);
        let order = Uuid::from_u128(42);
        let key_scope = if testnet {
            [b"current-lotus-testnet/order/".as_slice(), order.as_bytes()].concat()
        } else {
            order.as_bytes().to_vec()
        };
        let order_key = SecretKey::from_bytes(keys.address_key(&key_scope)).unwrap();
        let recipient =
            Address::from_xonly_pubkey(profile.address_network, &order_key.xonly_public_key().0);
        let root = hex::encode(recipient.branch_root());
        let payment_key = SecretKey::from_bytes([7; 32]).unwrap();
        let fee_key = SecretKey::from_bytes([8; 32]).unwrap();
        let provisional_payment = sign_refund(
            vec![RefundSpend::new(&"33".repeat(32), 0, 3_000_000, &payment_key).unwrap()],
            RefundSpend::new(&"44".repeat(32), 0, 2_000, &fee_key).unwrap(),
            &recipient,
            700_001,
            &chain_id,
        )
        .unwrap();
        let provisional_rpc = rpc_hash(&provisional_payment.txid);
        let provisional_wire = hex::encode(&provisional_payment.payload);
        let checkpoint_native = profile
            .checkpoint
            .map(str::to_owned)
            .unwrap_or_else(|| "1256".repeat(16));
        let checkpoint_rpc = rpc_hash(&checkpoint_native);
        let index_tip = "4bed".repeat(16);
        let rpc_tip = rpc_hash(&index_tip);

        let envelope = |tip: &str, data: Value| {
            json!({
                "api_version": "1", "snapshot_token": "pinned-fixture",
                "snapshot": {"chain_id": profile.chain_id, "genesis": profile.index_genesis,
                    "profile_id": profile.index_profile, "service_epoch": "fixture", "generation": "2",
                    "tip": tip, "height": "2"},
                "coverage": {"complete": true, "scope": "canonical_confirmed",
                    "from_height": "0", "through_height": "2"},
                "data": data,
            })
        };

        let checkpoint = envelope(
            &index_tip,
            json!({
                "block_id": checkpoint_native, "height": "1", "status": "confirmed",
            }),
        );
        let observed = envelope(
            &index_tip,
            json!({
                "items": [{"record": {"txid": "11".repeat(32), "out_idx": "0", "value": "1300000",
                    "flags": "0", "token_id": ZERO_TOKEN, "has_token": false, "has_state": false,
                    "is_burn": false, "branches": [root], "paths": [["0"]],
                    "creation": {"height": "1", "tx_index": "1"}, "spend": null}}],
                "next_cursor": null, "exhausted": true,
            }),
        );
        let wrong_tip = Arc::new(AtomicBool::new(false));
        let wrong_tip_for_rpc = Arc::clone(&wrong_tip);
        let crowded = Arc::new(AtomicBool::new(false));
        let crowded_for_rpc = Arc::clone(&crowded);
        let rpc_checkpoint = checkpoint_rpc.clone();
        let app = Router::new()
            .route(
                "/",
                post(move |Json(body): Json<Value>| {
                    let provisional_rpc = provisional_rpc.clone();
                    let provisional_wire = provisional_wire.clone();
                    let rpc_checkpoint = rpc_checkpoint.clone();
                    let rpc_tip = rpc_tip.clone();
                    let wrong_tip = Arc::clone(&wrong_tip_for_rpc);
                    let crowded = Arc::clone(&crowded_for_rpc);
                    async move {
                        let result = match body["method"].as_str().unwrap() {
                            "getnetworkinfo" => {
                                json!({"networkactive":testnet,"connections":u32::from(testnet)})
                            }
                            "getblockchaininfo" => {
                                json!({"chain":"test","initialblockdownload":false})
                            }
                            "getblockhash" if body["params"][0] == 0 => json!(profile.rpc_genesis),
                            "getblockhash" => json!(rpc_checkpoint),
                            "getbestblockhash" if wrong_tip.load(Ordering::SeqCst) => {
                                json!("99".repeat(32))
                            }
                            "getbestblockhash" => json!(rpc_tip),
                            "getrawmempool" if crowded.load(Ordering::SeqCst) => {
                                let txids: Vec<_> = (0..=MAX_MEMPOOL_TRANSACTIONS)
                                    .map(|n| format!("{n:064x}"))
                                    .collect();
                                json!({"txids":txids,"mempool_sequence":8})
                            }
                            "getrawmempool" => {
                                json!({"txids":[provisional_rpc],"mempool_sequence":7})
                            }
                            "getrawtransaction" => {
                                assert_eq!(body["params"][0], provisional_rpc);
                                json!(provisional_wire)
                            }
                            _ => unreachable!("unexpected fixture RPC method"),
                        };
                        Json(json!({"result":result,"error":null,"id":body["id"]}))
                    }
                }),
            )
            .route(
                "/v2/explorer/v1/blocks/by-height/1",
                get(move || async move { Json(checkpoint) }),
            )
            .route(
                "/v2/explorer/v1/branches/outputs",
                post(move |Json(body): Json<Value>| {
                    let observed = observed.clone();
                    let root = root.clone();
                    async move {
                        assert_eq!(body["any_branch"], json!([root]));
                        Json(observed)
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = Client::builder().no_proxy().build().unwrap();
        let chain = NativeChain {
            pool: PgPoolOptions::new()
                .connect_lazy("postgres://unused@127.0.0.1/unused")
                .unwrap(),
            keys,
            profile,
            signing_chain: chain_id,
            rpc: RpcClient::with_client(&endpoint, RpcAuth::None, http.clone()),
            explorer: Url::parse(&endpoint).unwrap(),
            http,
            checkpoint: checkpoint_rpc,
            confirmations: 1,
        };
        let address = chain.address(order).unwrap();
        assert_eq!(address, recipient.encode());
        let snapshot = chain.outputs(&address).await.unwrap();
        assert!(snapshot.mempool_complete);
        let outputs = snapshot.outputs;
        assert_eq!(outputs.len(), 2);
        assert_eq!(outputs[0].confirmations, 2);
        assert_eq!(outputs[0].atoms, 1_300_000);
        assert_eq!(outputs[1].txid, provisional_payment.txid);
        assert_eq!(outputs[1].confirmations, 0);
        assert_eq!(outputs[1].atoms, 700_001);
        crowded.store(true, Ordering::SeqCst);
        let crowded_snapshot = chain.outputs(&address).await;
        if testnet {
            let snapshot = crowded_snapshot.unwrap();
            assert!(!snapshot.mempool_complete);
            assert_eq!(snapshot.outputs.len(), 1);
            assert_eq!(snapshot.outputs[0].confirmations, 2);
        } else {
            assert!(crowded_snapshot.is_err());
        }
        wrong_tip.store(true, Ordering::SeqCst);
        assert!(chain.outputs(&address).await.is_err());
        server.abort();
    }
}
