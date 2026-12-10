use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{engine::EngineError, namespaced_id::NamespacedId};

/// A currency accepted by an economy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Currency {
    id: String,
    name: String,
    minor_units: u8,
}

impl Currency {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        minor_units: u8,
    ) -> Result<Self, EngineError> {
        let id = id.into();
        let name = name.into();
        NamespacedId::parse(&id)?;
        if name.trim().is_empty() {
            return Err(invalid(
                "ECONOMY_CURRENCY_NAME_INVALID",
                "currency name cannot be empty",
            ));
        }
        Ok(Self {
            id,
            name,
            minor_units,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn minor_units(&self) -> u8 {
        self.minor_units
    }
}

/// Integer balances keyed by currency ID. Integer minor units avoid rounding drift.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Balances {
    amounts: BTreeMap<String, u64>,
}

impl Balances {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn amount(&self, currency_id: &str) -> u64 {
        self.amounts.get(currency_id).copied().unwrap_or_default()
    }

    pub fn credit(&mut self, currency_id: &str, amount: u64) -> Result<(), EngineError> {
        NamespacedId::parse(currency_id.to_string())?;
        let next = self
            .amount(currency_id)
            .checked_add(amount)
            .ok_or_else(|| invalid("ECONOMY_BALANCE_OVERFLOW", "currency balance overflow"))?;
        self.amounts.insert(currency_id.to_string(), next);
        Ok(())
    }

    pub fn debit(&mut self, currency_id: &str, amount: u64) -> Result<(), EngineError> {
        NamespacedId::parse(currency_id.to_string())?;
        let current = self.amount(currency_id);
        if current < amount {
            return Err(invalid(
                "ECONOMY_INSUFFICIENT_FUNDS",
                format!("balance for {currency_id} is insufficient"),
            ));
        }
        self.amounts
            .insert(currency_id.to_string(), current - amount);
        Ok(())
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, u64)> {
        self.amounts
            .iter()
            .map(|(id, amount)| (id.as_str(), *amount))
    }
}

/// A signed price adjustment in basis points (10_000 = 100%).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PriceModifier {
    source: String,
    basis_points: i32,
}

/// Input passed to a game-specific price resolver. Reputation values are
/// keyed by faction ID and are captured by the caller for the active buyer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceQuoteContext {
    pub vendor_id: String,
    pub item_id: String,
    pub currency_id: String,
    pub base_price: u64,
    pub modifiers: Vec<PriceModifier>,
    pub faction_reputations: BTreeMap<String, i64>,
}

/// Extension point for deterministic barter and game-specific pricing rules.
pub trait PriceResolver {
    fn resolve(&self, context: &PriceQuoteContext) -> Result<u64, EngineError>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultPriceResolver;

impl PriceResolver for DefaultPriceResolver {
    fn resolve(&self, context: &PriceQuoteContext) -> Result<u64, EngineError> {
        calculate_price(context.base_price, &context.modifiers)
    }
}

/// Resolves a quote through the supplied game-specific pricing policy.
pub fn resolve_price(
    resolver: &impl PriceResolver,
    context: &PriceQuoteContext,
) -> Result<u64, EngineError> {
    resolver.resolve(context)
}

impl PriceModifier {
    pub fn new(source: impl Into<String>, basis_points: i32) -> Self {
        Self {
            source: source.into(),
            basis_points,
        }
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn basis_points(&self) -> i32 {
        self.basis_points
    }
}

/// Calculates a non-negative integer price, applying modifiers additively.
pub fn calculate_price(base: u64, modifiers: &[PriceModifier]) -> Result<u64, EngineError> {
    let adjustment = modifiers.iter().try_fold(10_000_i64, |total, modifier| {
        total
            .checked_add(i64::from(modifier.basis_points))
            .ok_or_else(|| invalid("ECONOMY_PRICE_OVERFLOW", "price modifier overflow"))
    })?;
    if adjustment < 0 {
        return Err(invalid(
            "ECONOMY_PRICE_INVALID",
            "price modifiers cannot reduce a price below zero",
        ));
    }
    let scaled = u128::from(base)
        .checked_mul(adjustment as u128)
        .ok_or_else(|| invalid("ECONOMY_PRICE_OVERFLOW", "price calculation overflow"))?;
    u64::try_from(scaled.div_ceil(10_000))
        .map_err(|_| invalid("ECONOMY_PRICE_OVERFLOW", "calculated price exceeds u64"))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RestockRule {
    interval_ticks: u64,
    quantities: BTreeMap<String, u32>,
}

impl RestockRule {
    pub fn new(
        interval_ticks: u64,
        quantities: BTreeMap<String, u32>,
    ) -> Result<Self, EngineError> {
        if interval_ticks == 0
            || quantities.is_empty()
            || quantities.values().any(|quantity| *quantity == 0)
        {
            return Err(invalid(
                "ECONOMY_RESTOCK_RULE_INVALID",
                "restock interval and quantities must be greater than zero",
            ));
        }
        for item_id in quantities.keys() {
            NamespacedId::parse(item_id.clone())?;
        }
        Ok(Self {
            interval_ticks,
            quantities,
        })
    }
    pub fn interval_ticks(&self) -> u64 {
        self.interval_ticks
    }
    pub fn quantities(&self) -> &BTreeMap<String, u32> {
        &self.quantities
    }
}

/// Static vendor configuration. Prices are in the currency's minor units.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VendorDefinition {
    id: String,
    currency_id: String,
    buy_prices: BTreeMap<String, u64>,
    sell_prices: BTreeMap<String, u64>,
    restock: Option<RestockRule>,
}

impl VendorDefinition {
    pub fn new(id: impl Into<String>, currency_id: impl Into<String>) -> Result<Self, EngineError> {
        let id = id.into();
        let currency_id = currency_id.into();
        NamespacedId::parse(&id)?;
        NamespacedId::parse(&currency_id)?;
        Ok(Self {
            id,
            currency_id,
            buy_prices: BTreeMap::new(),
            sell_prices: BTreeMap::new(),
            restock: None,
        })
    }

    pub fn with_buy_price(
        mut self,
        item_id: impl Into<String>,
        price: u64,
    ) -> Result<Self, EngineError> {
        let item_id = item_id.into();
        NamespacedId::parse(&item_id)?;
        self.buy_prices.insert(item_id, price);
        Ok(self)
    }
    pub fn with_sell_price(
        mut self,
        item_id: impl Into<String>,
        price: u64,
    ) -> Result<Self, EngineError> {
        let item_id = item_id.into();
        NamespacedId::parse(&item_id)?;
        self.sell_prices.insert(item_id, price);
        Ok(self)
    }
    pub fn with_restock(mut self, rule: RestockRule) -> Self {
        self.restock = Some(rule);
        self
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn currency_id(&self) -> &str {
        &self.currency_id
    }
    pub fn buy_price(&self, item_id: &str) -> Option<u64> {
        self.buy_prices.get(item_id).copied()
    }
    pub fn sell_price(&self, item_id: &str) -> Option<u64> {
        self.sell_prices.get(item_id).copied()
    }
}

/// Mutable stock and restock clock for a vendor.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct VendorState {
    stock: BTreeMap<String, u32>,
    last_restock_tick: u64,
    balances: Balances,
}

impl VendorState {
    pub fn new(stock: BTreeMap<String, u32>, current_tick: u64) -> Result<Self, EngineError> {
        for (item_id, quantity) in &stock {
            NamespacedId::parse(item_id.clone())?;
            if *quantity == 0 {
                return Err(invalid(
                    "ECONOMY_STOCK_INVALID",
                    "vendor stock quantities must be greater than zero",
                ));
            }
        }
        Ok(Self {
            stock,
            last_restock_tick: current_tick,
            balances: Balances::new(),
        })
    }
    pub fn with_balances(mut self, balances: Balances) -> Self {
        self.balances = balances;
        self
    }
    pub fn quantity(&self, item_id: &str) -> u32 {
        self.stock.get(item_id).copied().unwrap_or_default()
    }
    pub fn stock(&self) -> &BTreeMap<String, u32> {
        &self.stock
    }
    pub fn last_restock_tick(&self) -> u64 {
        self.last_restock_tick
    }
    pub fn balances(&self) -> &Balances {
        &self.balances
    }

    /// Applies every elapsed restock interval. Stock additions saturate at u32::MAX.
    pub fn restock(
        &mut self,
        definition: &VendorDefinition,
        current_tick: u64,
    ) -> Result<u64, EngineError> {
        let Some(rule) = &definition.restock else {
            return Ok(0);
        };
        if current_tick < self.last_restock_tick {
            return Err(invalid(
                "ECONOMY_TICK_REVERSED",
                "restock tick cannot move backwards",
            ));
        }
        let intervals = (current_tick - self.last_restock_tick) / rule.interval_ticks;
        if intervals == 0 {
            return Ok(0);
        }
        for (item_id, quantity) in &rule.quantities {
            let addition = u64::from(*quantity)
                .saturating_mul(intervals)
                .min(u64::from(u32::MAX)) as u32;
            let next = self.quantity(item_id).saturating_add(addition);
            self.stock.insert(item_id.clone(), next);
        }
        self.last_restock_tick += intervals * rule.interval_ticks;
        Ok(intervals)
    }

    /// Atomically transfers currency from the buyer and stock out of the vendor.
    pub fn buy(
        &mut self,
        definition: &VendorDefinition,
        buyer: &mut Balances,
        item_id: &str,
        quantity: u32,
        modifiers: &[PriceModifier],
    ) -> Result<u64, EngineError> {
        self.buy_with_resolver(
            definition,
            buyer,
            item_id,
            quantity,
            modifiers,
            &BTreeMap::new(),
            &DefaultPriceResolver,
        )
    }

    #[allow(clippy::too_many_arguments)] // Keeps every price input explicit at the settlement boundary.
    pub fn buy_with_resolver(
        &mut self,
        definition: &VendorDefinition,
        buyer: &mut Balances,
        item_id: &str,
        quantity: u32,
        modifiers: &[PriceModifier],
        faction_reputations: &BTreeMap<String, i64>,
        resolver: &impl PriceResolver,
    ) -> Result<u64, EngineError> {
        if quantity == 0 {
            return Err(invalid(
                "ECONOMY_QUANTITY_INVALID",
                "trade quantity must be greater than zero",
            ));
        }
        let available = self.quantity(item_id);
        if available < quantity {
            return Err(invalid(
                "ECONOMY_STOCK_INSUFFICIENT",
                format!("vendor has {available} units of {item_id}"),
            ));
        }
        let base = definition.buy_price(item_id).ok_or_else(|| {
            invalid(
                "ECONOMY_ITEM_UNAVAILABLE",
                format!("vendor does not sell {item_id}"),
            )
        })?;
        let unit_price = resolve_price(
            resolver,
            &PriceQuoteContext {
                vendor_id: definition.id.clone(),
                item_id: item_id.to_string(),
                currency_id: definition.currency_id.clone(),
                base_price: base,
                modifiers: modifiers.to_vec(),
                faction_reputations: faction_reputations.clone(),
            },
        )?;
        let total = unit_price
            .checked_mul(u64::from(quantity))
            .ok_or_else(|| invalid("ECONOMY_PRICE_OVERFLOW", "trade total overflow"))?;
        if buyer.amount(&definition.currency_id) < total {
            return Err(invalid(
                "ECONOMY_INSUFFICIENT_FUNDS",
                "buyer cannot afford this trade",
            ));
        }
        let mut next_buyer = buyer.clone();
        let mut next_vendor_balances = self.balances.clone();
        next_buyer.debit(&definition.currency_id, total)?;
        next_vendor_balances.credit(&definition.currency_id, total)?;
        let remaining = available - quantity;
        *buyer = next_buyer;
        self.balances = next_vendor_balances;
        if remaining == 0 {
            self.stock.remove(item_id);
        } else {
            self.stock.insert(item_id.to_string(), remaining);
        }
        Ok(total)
    }

    /// Atomically transfers currency to the seller and adds the sold goods to vendor stock.
    pub fn sell(
        &mut self,
        definition: &VendorDefinition,
        seller: &mut Balances,
        item_id: &str,
        quantity: u32,
        modifiers: &[PriceModifier],
    ) -> Result<u64, EngineError> {
        self.sell_with_resolver(
            definition,
            seller,
            item_id,
            quantity,
            modifiers,
            &BTreeMap::new(),
            &DefaultPriceResolver,
        )
    }

    #[allow(clippy::too_many_arguments)] // Keeps every price input explicit at the settlement boundary.
    pub fn sell_with_resolver(
        &mut self,
        definition: &VendorDefinition,
        seller: &mut Balances,
        item_id: &str,
        quantity: u32,
        modifiers: &[PriceModifier],
        faction_reputations: &BTreeMap<String, i64>,
        resolver: &impl PriceResolver,
    ) -> Result<u64, EngineError> {
        if quantity == 0 {
            return Err(invalid(
                "ECONOMY_QUANTITY_INVALID",
                "trade quantity must be greater than zero",
            ));
        }
        let base = definition.sell_price(item_id).ok_or_else(|| {
            invalid(
                "ECONOMY_ITEM_UNAVAILABLE",
                format!("vendor does not buy {item_id}"),
            )
        })?;
        let unit_price = resolve_price(
            resolver,
            &PriceQuoteContext {
                vendor_id: definition.id.clone(),
                item_id: item_id.to_string(),
                currency_id: definition.currency_id.clone(),
                base_price: base,
                modifiers: modifiers.to_vec(),
                faction_reputations: faction_reputations.clone(),
            },
        )?;
        let total = unit_price
            .checked_mul(u64::from(quantity))
            .ok_or_else(|| invalid("ECONOMY_PRICE_OVERFLOW", "trade total overflow"))?;
        let next_stock = self
            .quantity(item_id)
            .checked_add(quantity)
            .ok_or_else(|| invalid("ECONOMY_STOCK_OVERFLOW", "vendor stock overflow"))?;
        let mut next_seller = seller.clone();
        let mut next_vendor_balances = self.balances.clone();
        next_vendor_balances.debit(&definition.currency_id, total)?;
        next_seller.credit(&definition.currency_id, total)?;
        *seller = next_seller;
        self.balances = next_vendor_balances;
        self.stock.insert(item_id.to_string(), next_stock);
        Ok(total)
    }
}

fn invalid(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balances_and_price_modifiers_are_checked() {
        let mut balances = Balances::new();
        balances.credit("game:gold", 1_000).unwrap();
        balances.debit("game:gold", 250).unwrap();
        assert_eq!(balances.amount("game:gold"), 750);
        assert_eq!(
            calculate_price(100, &[PriceModifier::new("reputation", -1_000)]).unwrap(),
            90
        );
        assert!(balances.debit("game:gold", 751).is_err());
    }

    #[test]
    fn price_resolver_receives_faction_reputation_context() {
        struct GuildDiscount;
        impl PriceResolver for GuildDiscount {
            fn resolve(&self, context: &PriceQuoteContext) -> Result<u64, EngineError> {
                let mut modifiers = context.modifiers.clone();
                if context
                    .faction_reputations
                    .get("game:guild")
                    .copied()
                    .unwrap_or(0)
                    >= 50
                {
                    modifiers.push(PriceModifier::new("game:guild_reputation", -1_000));
                }
                calculate_price(context.base_price, &modifiers)
            }
        }

        let context = PriceQuoteContext {
            vendor_id: "game:merchant".into(),
            item_id: "game:potion".into(),
            currency_id: "game:gold".into(),
            base_price: 100,
            modifiers: Vec::new(),
            faction_reputations: BTreeMap::from([("game:guild".into(), 60)]),
        };
        assert_eq!(resolve_price(&GuildDiscount, &context).unwrap(), 90);
        assert_eq!(resolve_price(&DefaultPriceResolver, &context).unwrap(), 100);
    }

    #[test]
    fn vendor_trade_and_restock_are_deterministic() {
        let rule = RestockRule::new(5, BTreeMap::from([("game:potion".into(), 2)])).unwrap();
        let definition = VendorDefinition::new("game:merchant", "game:gold")
            .unwrap()
            .with_buy_price("game:potion", 10)
            .unwrap()
            .with_sell_price("game:potion", 4)
            .unwrap()
            .with_restock(rule);
        let mut vendor = VendorState::new(BTreeMap::from([("game:potion".into(), 3)]), 0).unwrap();
        let mut buyer = Balances::new();
        buyer.credit("game:gold", 100).unwrap();
        assert_eq!(
            vendor
                .buy(&definition, &mut buyer, "game:potion", 2, &[])
                .unwrap(),
            20
        );
        assert_eq!(buyer.amount("game:gold"), 80);
        assert_eq!(vendor.quantity("game:potion"), 1);
        assert_eq!(vendor.balances().amount("game:gold"), 20);
        assert_eq!(vendor.restock(&definition, 12).unwrap(), 2);
        assert_eq!(vendor.quantity("game:potion"), 5);
        let mut seller = Balances::new();
        assert_eq!(
            vendor
                .sell(&definition, &mut seller, "game:potion", 1, &[])
                .unwrap(),
            4
        );
        assert_eq!(seller.amount("game:gold"), 4);
        assert_eq!(vendor.balances().amount("game:gold"), 16);
    }
}
