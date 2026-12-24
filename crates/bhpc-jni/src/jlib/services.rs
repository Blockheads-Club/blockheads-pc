//! The Google services the Android build talks to, answered the way a device without them answers.
//!
//! - **In-app billing** (`com.apportable.iap.ApportableIAP`). On Android the class starts Google's billing helper and,
//!   when that fails, keeps `mBillingSupported` false: `setupFinished` still reaches the native side, every request
//!   (`querySkus`, `purchaseObject`, `restoreTransactions`) answers false. Here the setup ends the same way, and a
//!   product query fails at once (`querySkusResponse(.., error = true)`) instead of never answering, so the native
//!   StoreKit releases its request. Nothing is ever bought: the store keeps its `...` prices and purchases fail.
//!   With [`crate::Platform::free_time_crystals`] the store is open instead, for the game's time crystal packs
//!   ([`CrystalShop`]), and with [`crate::Platform::free_double_time`] for its double-time upgrade
//!   ([`FreeStore::DOUBLE_TIME`]): a product query lists what it asks for of those at price 0, and buying one
//!   completes at once (`purchaseStateDidChange(.., "PURCHASED", ..)`). The game's own shop screens, its thank-you
//!   messages and its bookkeeping then run as after a purchase on a phone; no money, Google account or server is
//!   involved. [`FreeStore`] is what is on the shelf in a run.
//! - **Google Play Games** (`com.apportable.plusgames.PlusGamesManager`). A sign-in (`connect`) fails with
//!   `SERVICE_MISSING`, as on a device without Play services: `nativeOnConnectionFailed` tells the game, which clears
//!   its "sign in" setting.
//!
//! The game itself shows nothing for either: its store keeps `...` on every price (there are no products to show
//! or buy) and "View achievements" only asks whether the player is signed in (`isLoggedIn`), then stops (it signs
//! in once per run, at start-up). So the host tells the user ([`Vm::take_notices`]), once they have touched the game:
//! the start-up sign-in stays quiet. "View achievements" is recognised by its lone `isLoggedIn`: the return to the
//! main menu asks the same, but queries the store's products right after it ([`GAMES_CHECK_MS`]).

use super::{boolean, void};
use crate::value::{ClassId, Obj, Value};
use crate::vm::{Call, JResult, Vm};
use std::collections::HashMap;

/// The message shown when the user asks for achievements or leaderboards.
pub const GAMES_NOTICE: &str = "ACHIEVEMENTS ARE NOT AVAILABLE ON PC";
/// How long after an `isLoggedIn` a product query still marks it as the main menu's (not "View achievements").
pub const GAMES_CHECK_MS: u64 = 400;
/// The message shown when the user tries to buy.
pub const STORE_NOTICE: &str = "IN-APP PURCHASES ARE NOT AVAILABLE ON PC";
/// `ConnectionResult.SERVICE_MISSING`.
pub const SERVICE_MISSING: i32 = 1;
/// What a failed product query reports (the text of Google's `IabResult` for `BILLING_RESPONSE_RESULT_BILLING_UNAVAILABLE`).
pub const BILLING_UNAVAILABLE: &str =
    "IabResult: Billing service unavailable on device. (response: 3:Billing Unavailable)";

/// `ApportableIAP.purchaseStateDidChange`: peer, notification id (IAB v2), state, product id, quantity, purchase time
/// (ms), order id, purchase data, signature, start id (IAB v2), request id, purchase token, restored, IAB v3.
const PURCHASE_STATE_SIG: &str = "(JLjava/lang/String;Ljava/lang/String;Ljava/lang/String;IJLjava/lang/String;\
                                  Ljava/lang/String;Ljava/lang/String;ILjava/lang/String;Ljava/lang/String;ZZ)V";

const IAP: &str = "com/apportable/iap/ApportableIAP";
const GAMES: &str = "com/apportable/plusgames/PlusGamesManager";
const CALLBACK: &str = "com/apportable/HostCallback";

/// The shelf behind [`crate::Platform::free_time_crystals`]: the game's time crystal packs. What a pack holds is the
/// game's business; the store only lists the packs and says "bought".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrystalShop;

impl CrystalShop {
    /// Product ids of the game's time crystal packs.
    pub const PACKS: [&'static str; 4] = ["crystalsage", "crystalsepoch", "crystalsera", "crystalseon"];

    /// Whether `product` is one of the packs.
    pub fn sells(product: &str) -> bool {
        Self::PACKS.contains(&product)
    }
}

/// What the store hands out for nothing in a run: the time crystal packs, the double-time upgrade, both or (by
/// default) nothing. Cloud world credit is never on the shelf.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FreeStore {
    /// The time crystal packs ([`CrystalShop`], [`crate::Platform::free_time_crystals`]).
    pub time_crystals: bool,
    /// The double-time upgrade ([`crate::Platform::free_double_time`]).
    pub double_time: bool,
}

impl FreeStore {
    /// Product id of the double-time upgrade, sold at a portal: crafting then takes half the time.
    pub const DOUBLE_TIME: &'static str = "doubletimeb";

    /// The store `platform` asks for.
    pub fn of(platform: &crate::Platform) -> FreeStore {
        FreeStore { time_crystals: platform.free_time_crystals, double_time: platform.free_double_time }
    }

    /// Something is on the shelf.
    pub fn is_open(self) -> bool {
        self.time_crystals || self.double_time
    }

    /// Whether `product` is on the shelf.
    pub fn sells(self, product: &str) -> bool {
        (self.time_crystals && CrystalShop::sells(product)) || (self.double_time && product == Self::DOUBLE_TIME)
    }

    /// The answer to a product query for `skus` (product ids joined by commas): Google's `SkuDetails` JSON of what
    /// is on the shelf among them, at price 0. `None` when it asks for nothing that is.
    pub fn details(self, skus: &str) -> Option<String> {
        let found: Vec<String> = skus.split(',').map(str::trim).filter(|id| self.sells(id)).map(Self::sku).collect();
        (!found.is_empty()).then(|| format!("[{}]", found.join(",")))
    }

    fn sku(id: &str) -> String {
        format!(
            r#"{{"productId":"{id}","type":"inapp","price":"0.00","price_amount_micros":"0","price_currency_code":"USD","title":"{id}","description":""}}"#
        )
    }

    /// The store in a few words, for the log.
    pub fn summary(self) -> &'static str {
        match (self.time_crystals, self.double_time) {
            (false, false) => "unavailable",
            (true, false) => "time crystal packs are free",
            (false, true) => "double time is free",
            (true, true) => "time crystal packs and double time are free",
        }
    }
}

/// One product handed over by the [`FreeStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Purchase {
    pub product: String,
    /// Which purchase of this run it is.
    pub number: u32,
    /// When, as Unix time in milliseconds.
    pub time_ms: u64,
}

impl Purchase {
    /// The order id. It is not one of Google's and says so.
    pub fn order_id(&self) -> String {
        format!("BHPC-FREE.{}-{}", self.time_ms, self.number)
    }

    /// The purchase token the game hands back to consume the pack.
    pub fn token(&self) -> String {
        format!("bhpc-free-{}-{}", self.time_ms, self.number)
    }

    /// Google's purchase data JSON (`INAPP_PURCHASE_DATA`) of this purchase by the app `package`.
    pub fn data(&self, package: &str) -> String {
        format!(
            r#"{{"orderId":"{}","packageName":"{package}","productId":"{}","purchaseTime":{},"purchaseState":0,"purchaseToken":"{}"}}"#,
            self.order_id(),
            self.product,
            self.time_ms,
            self.token()
        )
    }

    /// The arguments of the `purchaseStateDidChange` that reports it bought, for the store object with the native
    /// `peer` and the game's purchase request `request`.
    pub(crate) fn bought(&self, peer: Value, request: String, package: &str, v3: Value) -> Vec<Arg> {
        vec![
            Arg::V(peer),
            Arg::V(Value::Ref(None)),
            Arg::S("PURCHASED".into()),
            Arg::S(self.product.clone()),
            Arg::V(Value::Int(1)),
            Arg::V(Value::Long(self.time_ms as i64)),
            Arg::S(self.order_id()),
            Arg::S(self.data(package)),
            Arg::S(String::new()),
            Arg::V(Value::Int(0)),
            Arg::S(request),
            Arg::S(self.token()),
            Arg::V(Value::Int(0)),
            Arg::V(v3),
        ]
    }
}

/// An argument of a deferred call: a value, or a string made when the call runs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Arg {
    V(Value),
    S(String),
}

/// A Java-to-native callback that runs later on the main looper (where Android's listeners run).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Deferred {
    /// Instance natives: the receiver; static natives: `None`.
    pub recv: Option<Obj>,
    pub class: &'static str,
    pub name: &'static str,
    pub sig: &'static str,
    pub args: Vec<Arg>,
}

/// Host-side state of the services.
#[derive(Debug, Default)]
pub(crate) struct Services {
    /// Messages for the user, oldest first.
    pub notices: Vec<String>,
    /// The user has touched the game.
    pub active: bool,
    pub deferred: HashMap<i32, Deferred>,
    pub next_id: i32,
    /// An `isLoggedIn` after user input: when to tell that achievements are not available (unless a product query
    /// comes first).
    pub games_check: Option<u64>,
    /// Products the [`FreeStore`] has handed over in this run.
    pub purchases: u32,
}

impl Vm {
    /// Messages the host should show the user since the last call (for example "achievements are not available").
    pub fn take_notices(&self) -> Vec<String> {
        let now = self.now_ms();
        if self.st().services.games_check.is_some_and(|t| t <= now) {
            self.st().services.games_check = None;
            self.notice(GAMES_NOTICE);
        }
        std::mem::take(&mut self.st().services.notices)
    }

    /// The user interacted with the game: from now on the services' failures are told (see [`Vm::take_notices`]).
    pub fn note_user_input(&self) {
        self.st().services.active = true;
    }

    /// Queue `text` for the user unless it is already waiting; silent before the first user input.
    pub(crate) fn notice(&self, text: &str) {
        let mut st = self.st();
        let s = &mut st.services;
        if s.active && !s.notices.iter().any(|n| n == text) {
            s.notices.push(text.to_string());
        }
    }
}

/// Run `call` on the main looper.
pub(crate) fn defer(vm: &Vm, call: Deferred) {
    let id = {
        let mut st = vm.st();
        let s = &mut st.services;
        s.next_id += 1;
        let id = s.next_id;
        s.deferred.insert(id, call);
        id
    };
    let r = vm.alloc_object(vm.find_class(CALLBACK).unwrap_or(ClassId(0)));
    vm.set_field(r, "id", Value::Int(id));
    vm.post_main(r, 0);
}

fn run_deferred(c: &mut Call) -> JResult {
    let id = c.vm.get_field(c.this, "id").as_int();
    let Some(d) = c.vm.st().services.deferred.remove(&id) else { return void() };
    let args: Vec<Value> = d
        .args
        .iter()
        .map(|a| match a {
            Arg::V(v) => *v,
            Arg::S(s) => Value::Ref(Some(c.vm.new_string(s))),
        })
        .collect();
    match d.recv {
        Some(o) => c.vm.call_method(c.cpu, o, d.name, d.sig, &args)?,
        None => c.vm.call_static(c.cpu, d.class, d.name, d.sig, &args)?,
    };
    void()
}

/// The native peer of an `ApportableIAP` (`<init>(long, boolean)`).
fn iap_peer(c: &Call) -> Value {
    Value::Long(c.vm.get_field(c.this, "mObject").as_long())
}

/// What is on the shelf in this run.
fn store(c: &Call) -> FreeStore {
    FreeStore::of(c.vm.platform())
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// `purchaseObject(product, type, request)` at the [`FreeStore`]: a product on its shelf is handed over on the main
/// looper. False for anything else.
fn buy(c: &Call) -> bool {
    let Some(product) = c.string(0).filter(|p| store(c).sells(p)) else { return false };
    let number = {
        let mut st = c.vm.st();
        st.services.purchases += 1;
        st.services.purchases
    };
    let purchase = Purchase { product, number, time_ms: unix_ms() };
    c.vm.log(&format!("in-app billing: {} handed over for nothing ({})", purchase.product, purchase.order_id()));
    let package = c.vm.platform().package_name.clone();
    let args =
        purchase.bought(iap_peer(c), c.string(2).unwrap_or_default(), &package, c.vm.get_field(c.this, "mIabV3"));
    defer(c.vm, Deferred { recv: None, class: IAP, name: "purchaseStateDidChange", sig: PURCHASE_STATE_SIG, args });
    true
}

pub(crate) fn install(vm: &Vm) {
    vm.define(CALLBACK).implements(&["java/lang/Runnable"]).field("id", "I").method("run", "()V", run_deferred);
    vm.define(IAP)
        .field("mObject", "J")
        .field("mIabV3", "Z")
        .natives(&[
            ("purchaseRequestDidError", "(JLjava/lang/String;Ljava/lang/String;Ljava/lang/String;)V", true),
            ("purchaseStateDidChange", PURCHASE_STATE_SIG, true),
            ("querySkusResponse", "(JJLjava/lang/String;Z)V", true),
            ("restorePurchasesCompleted", "(J)V", true),
            ("restorePurchasesDidError", "(JLjava/lang/String;)V", true),
            ("setupFinished", "(J)V", true),
        ])
        .method("<init>", "(JZ)V", |c| {
            let peer = Value::Long(c.long(0));
            c.vm.set_field(c.this, "mObject", peer);
            c.vm.set_field(c.this, "mIabV3", Value::Int(c.int(1)));
            c.vm.log(&format!("in-app billing: {} (no Google Play billing on PC)", store(c).summary()));
            defer(
                c.vm,
                Deferred { recv: None, class: IAP, name: "setupFinished", sig: "(J)V", args: vec![Arg::V(peer)] },
            );
            void()
        })
        .method("isBillingSupported", "()Z", |c| boolean(store(c).is_open()))
        .method("areSubscriptionsSupported", "()Z", |_| boolean(false))
        .method("querySkus", "(JLjava/lang/String;)Z", |c| {
            // No message here: the game queries its products by itself (start, back to the menu).
            c.vm.st().services.games_check = None;
            let (peer, request) = (iap_peer(c), Value::Long(c.long(0)));
            let found = c.string(1).and_then(|skus| store(c).details(&skus));
            let failed = found.is_none();
            defer(
                c.vm,
                Deferred {
                    recv: None,
                    class: IAP,
                    name: "querySkusResponse",
                    sig: "(JJLjava/lang/String;Z)V",
                    args: vec![
                        Arg::V(peer),
                        Arg::V(request),
                        Arg::S(found.unwrap_or(BILLING_UNAVAILABLE.into())),
                        Arg::V(Value::Int(failed.into())),
                    ],
                },
            );
            boolean(true)
        })
        .method("purchaseObject", "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z", |c| {
            if buy(c) {
                return boolean(true);
            }
            c.vm.notice(STORE_NOTICE);
            boolean(false)
        })
        .method("restoreTransactions", "()Z", |_| boolean(false))
        .method("consumePurchase", "(Ljava/lang/String;)Z", |c| boolean(store(c).is_open()))
        .method("confirmNotification", "(Ljava/lang/String;I)V", |_| void())
        .method("handleActivityResult", "(IILandroid/content/Intent;)Z", |_| boolean(false));
    vm.define(GAMES)
        .field("mObject", "I")
        .method("<init>", "(ILandroid/app/Activity;)V", |c| {
            let peer = Value::Int(c.int(0));
            c.vm.set_field(c.this, "mObject", peer);
            void()
        })
        .method("connect", "(Landroid/view/View;)V", |c| {
            c.vm.log("Google Play Games: sign-in fails (no Play services on PC)");
            c.vm.notice(GAMES_NOTICE);
            let peer = c.vm.get_field(c.this, "mObject");
            defer(
                c.vm,
                Deferred {
                    recv: Some(c.this),
                    class: GAMES,
                    name: "nativeOnConnectionFailed",
                    sig: "(II)V",
                    args: vec![Arg::V(peer), Arg::V(Value::Int(SERVICE_MISSING))],
                },
            );
            void()
        })
        .method("isLoggedIn", "()Z", |c| {
            let at = c.vm.now_ms() + GAMES_CHECK_MS;
            let mut st = c.vm.st();
            if st.services.active {
                st.services.games_check = Some(at);
            }
            boolean(false)
        })
        .method("isAchievementsLoaded", "()Z", |_| boolean(false))
        .method("getShouldShowInvitationInbox", "()Z", |_| boolean(false))
        .method("showAchievements", "()V", |c| {
            c.vm.notice(GAMES_NOTICE);
            void()
        })
        .method("showLeaderboard", "(Ljava/lang/String;)V", |c| {
            c.vm.notice(GAMES_NOTICE);
            void()
        })
        .native("nativeOnConnectionFailed", "(II)V", false);
}
