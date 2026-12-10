use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineError;
use crate::namespaced_id::NamespacedId;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemStack {
    item_id: String,
    quantity: u32,
    #[serde(default)]
    weight_per_unit: f64,
    #[serde(default)]
    volume_per_unit: f64,
}

impl ItemStack {
    pub fn new(item_id: impl Into<String>, quantity: u32) -> Result<Self, EngineError> {
        let item_id = item_id.into();
        NamespacedId::parse(&item_id)?;
        if quantity == 0 {
            return Err(invalid_quantity(
                "item stack quantity must be greater than zero",
            ));
        }
        Ok(Self {
            item_id,
            quantity,
            weight_per_unit: 0.0,
            volume_per_unit: 0.0,
        })
    }
    pub fn item_id(&self) -> &str {
        &self.item_id
    }
    pub fn quantity(&self) -> u32 {
        self.quantity
    }
    pub fn weight_per_unit(&self) -> f64 {
        self.weight_per_unit
    }
    pub fn volume_per_unit(&self) -> f64 {
        self.volume_per_unit
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InventoryLimits {
    pub max_weight: Option<f64>,
    pub max_volume: Option<f64>,
    pub max_slots: Option<usize>,
}

impl InventoryLimits {
    pub fn new(
        max_weight: Option<f64>,
        max_volume: Option<f64>,
        max_slots: Option<usize>,
    ) -> Result<Self, EngineError> {
        let limits = Self {
            max_weight,
            max_volume,
            max_slots,
        };
        limits.validate()?;
        Ok(limits)
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.max_weight.is_some_and(|v| !v.is_finite() || v < 0.0)
            || self.max_volume.is_some_and(|v| !v.is_finite() || v < 0.0)
        {
            return Err(EngineError::validation(
                "INVENTORY_LIMIT_INVALID",
                "weight and volume limits must be finite and non-negative",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum BindingRule {
    #[default]
    None,
    OnPickup,
    OnEquip,
    Character,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemTemplate {
    id: String,
    max_stack: u32,
    weight: f64,
    volume: f64,
    tags: BTreeSet<String>,
    max_durability: Option<f64>,
    binding: BindingRule,
    container_limits: Option<InventoryLimits>,
}

impl ItemTemplate {
    pub fn new(id: impl Into<String>, max_stack: u32) -> Result<Self, EngineError> {
        let id = id.into();
        NamespacedId::parse(&id)?;
        if max_stack == 0 {
            return Err(invalid_quantity("item max stack must be greater than zero"));
        }
        Ok(Self {
            id,
            max_stack,
            weight: 0.0,
            volume: 0.0,
            tags: BTreeSet::new(),
            max_durability: None,
            binding: BindingRule::None,
            container_limits: None,
        })
    }
    pub fn with_dimensions(mut self, weight: f64, volume: f64) -> Result<Self, EngineError> {
        if !weight.is_finite() || weight < 0.0 || !volume.is_finite() || volume < 0.0 {
            return Err(EngineError::validation(
                "ITEM_DIMENSIONS_INVALID",
                "item weight and volume must be finite and non-negative",
            ));
        }
        self.weight = weight;
        self.volume = volume;
        Ok(self)
    }
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.insert(tag.into());
        self
    }
    pub fn with_durability(mut self, maximum: f64) -> Result<Self, EngineError> {
        if !maximum.is_finite() || maximum <= 0.0 {
            return Err(EngineError::validation(
                "ITEM_DURABILITY_INVALID",
                "maximum durability must be finite and greater than zero",
            ));
        }
        self.max_durability = Some(maximum);
        Ok(self)
    }
    pub fn with_binding(mut self, rule: BindingRule) -> Self {
        self.binding = rule;
        self
    }
    pub fn as_container(mut self, limits: InventoryLimits) -> Self {
        self.container_limits = Some(limits);
        self
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn max_stack(&self) -> u32 {
        self.max_stack
    }
    pub fn weight(&self) -> f64 {
        self.weight
    }
    pub fn volume(&self) -> f64 {
        self.volume
    }
    pub fn tags(&self) -> &BTreeSet<String> {
        &self.tags
    }
    pub fn max_durability(&self) -> Option<f64> {
        self.max_durability
    }
    pub fn container_limits(&self) -> Option<InventoryLimits> {
        self.container_limits
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        NamespacedId::parse(&self.id)?;
        if self.max_stack == 0
            || !self.weight.is_finite()
            || self.weight < 0.0
            || !self.volume.is_finite()
            || self.volume < 0.0
            || self
                .max_durability
                .is_some_and(|value| !value.is_finite() || value <= 0.0)
        {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_INVALID",
                format!(
                    "item template {} has invalid stack, dimensions, or durability values",
                    self.id
                ),
            ));
        }
        if let Some(limits) = self.container_limits {
            limits.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemInstance {
    instance_id: String,
    template_id: String,
    owner: Option<String>,
    bound_to: Option<String>,
    durability: Option<f64>,
    #[serde(default)]
    weight: f64,
    #[serde(default)]
    volume: f64,
    tags: BTreeSet<String>,
    metadata: BTreeMap<String, Value>,
}

impl ItemInstance {
    pub fn new(
        instance_id: impl Into<String>,
        template: &ItemTemplate,
        owner: Option<String>,
    ) -> Result<Self, EngineError> {
        let instance_id = instance_id.into();
        NamespacedId::parse(&instance_id)?;
        Ok(Self {
            instance_id,
            template_id: template.id.clone(),
            owner,
            bound_to: None,
            durability: template.max_durability,
            weight: template.weight,
            volume: template.volume,
            tags: template.tags.clone(),
            metadata: BTreeMap::new(),
        })
    }
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }
    pub fn template_id(&self) -> &str {
        &self.template_id
    }
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }
    pub fn bound_to(&self) -> Option<&str> {
        self.bound_to.as_deref()
    }
    pub fn durability(&self) -> Option<f64> {
        self.durability
    }
    pub fn weight(&self) -> f64 {
        self.weight
    }
    pub fn volume(&self) -> f64 {
        self.volume
    }
    pub fn tags(&self) -> &BTreeSet<String> {
        &self.tags
    }
    pub fn metadata(&self) -> &BTreeMap<String, Value> {
        &self.metadata
    }
    pub fn bind(
        &mut self,
        rule: BindingRule,
        actor_id: impl Into<String>,
    ) -> Result<(), EngineError> {
        if rule == BindingRule::None {
            return Ok(());
        }
        let actor_id = actor_id.into();
        if actor_id.trim().is_empty() {
            return Err(EngineError::validation(
                "ITEM_BINDING_INVALID",
                "binding owner cannot be empty",
            ));
        }
        if self
            .bound_to
            .as_ref()
            .is_some_and(|existing| existing != &actor_id)
        {
            return Err(EngineError::validation(
                "ITEM_ALREADY_BOUND",
                "item is already bound to another owner",
            ));
        }
        self.bound_to = Some(actor_id);
        Ok(())
    }
    pub fn set_metadata(&mut self, key: impl Into<String>, value: Value) {
        self.metadata.insert(key.into(), value);
    }
    pub fn add_tag(&mut self, tag: impl Into<String>) {
        self.tags.insert(tag.into());
    }
    pub fn damage(&mut self, amount: f64) -> Result<bool, EngineError> {
        if !amount.is_finite() || amount < 0.0 {
            return Err(EngineError::validation(
                "ITEM_DURABILITY_INVALID",
                "durability damage must be finite and non-negative",
            ));
        }
        let Some(value) = self.durability.as_mut() else {
            return Ok(false);
        };
        *value = (*value - amount).max(0.0);
        Ok(*value == 0.0)
    }
    pub fn repair(&mut self, amount: f64, template: &ItemTemplate) -> Result<(), EngineError> {
        if self.template_id != template.id {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                "instance does not belong to the supplied template",
            ));
        }
        if !amount.is_finite() || amount < 0.0 {
            return Err(EngineError::validation(
                "ITEM_DURABILITY_INVALID",
                "durability repair must be finite and non-negative",
            ));
        }
        if let (Some(value), Some(max)) = (self.durability.as_mut(), template.max_durability) {
            *value = (*value + amount).min(max);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemContainer {
    id: String,
    limits: InventoryLimits,
    inventory: Box<Inventory>,
}

impl ItemContainer {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn inventory(&self) -> &Inventory {
        &self.inventory
    }
    pub fn inventory_mut(&mut self) -> &mut Inventory {
        &mut self.inventory
    }
    pub fn limits(&self) -> InventoryLimits {
        self.limits
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Inventory {
    #[serde(default)]
    stacks: BTreeMap<String, ItemStack>,
    #[serde(default)]
    instances: BTreeMap<String, ItemInstance>,
    #[serde(default)]
    containers: BTreeMap<String, ItemContainer>,
    #[serde(default)]
    limits: InventoryLimits,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    owner: Option<String>,
    #[serde(default)]
    used_weight: f64,
    #[serde(default)]
    used_volume: f64,
}

impl Inventory {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_limits(limits: InventoryLimits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }
    pub fn set_owner(&mut self, owner: Option<String>) {
        self.owner = owner;
    }
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }
    pub fn limits(&self) -> InventoryLimits {
        self.limits
    }
    pub fn slot_count(&self) -> usize {
        self.stacks.len()
            + self.instances.len()
            + self
                .containers
                .keys()
                .filter(|id| !self.instances.contains_key(*id))
                .count()
    }
    pub fn add_stack(
        &mut self,
        item_id: impl Into<String>,
        quantity: u32,
        max_stack: u32,
    ) -> Result<u32, EngineError> {
        let item_id = item_id.into();
        NamespacedId::parse(&item_id)?;
        if quantity == 0 || max_stack == 0 {
            return Err(invalid_quantity(
                "item quantity and max stack must be greater than zero",
            ));
        }
        let existing = self.stacks.get(&item_id);
        let weight = existing.map_or(0.0, |stack| stack.weight_per_unit);
        let volume = existing.map_or(0.0, |stack| stack.volume_per_unit);
        self.add_stack_with_dimensions(item_id, quantity, max_stack, weight, volume)
    }
    pub fn add_from_template(
        &mut self,
        template: &ItemTemplate,
        quantity: u32,
    ) -> Result<u32, EngineError> {
        if quantity == 0 {
            return Err(invalid_quantity("item quantity must be greater than zero"));
        }
        self.add_stack_with_dimensions(
            template.id.clone(),
            quantity,
            template.max_stack,
            template.weight,
            template.volume,
        )
    }

    fn add_stack_with_dimensions(
        &mut self,
        item_id: String,
        quantity: u32,
        max_stack: u32,
        weight: f64,
        volume: f64,
    ) -> Result<u32, EngineError> {
        if !weight.is_finite() || weight < 0.0 || !volume.is_finite() || volume < 0.0 {
            return Err(EngineError::validation(
                "ITEM_DIMENSIONS_INVALID",
                "item weight and volume must be finite and non-negative",
            ));
        }
        let current = self.quantity(&item_id);
        let accepted = quantity.min(max_stack.saturating_sub(current));
        if accepted == 0 {
            return Ok(quantity);
        }
        let existing = self.stacks.get(&item_id);
        let previous_weight = existing.map_or(0.0, |stack| stack.weight_per_unit);
        let previous_volume = existing.map_or(0.0, |stack| stack.volume_per_unit);
        if (previous_weight != 0.0 && previous_weight != weight)
            || (previous_volume != 0.0 && previous_volume != volume)
        {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                format!("stack {item_id} has dimensions that differ from its template"),
            ));
        }
        let retroactive_weight = if previous_weight == 0.0 {
            weight * current as f64
        } else {
            0.0
        };
        let retroactive_volume = if previous_volume == 0.0 {
            volume * current as f64
        } else {
            0.0
        };
        self.ensure_capacity(
            retroactive_weight + weight * accepted as f64,
            retroactive_volume + volume * accepted as f64,
            existing.is_none(),
        )?;
        self.used_weight += retroactive_weight + weight * accepted as f64;
        self.used_volume += retroactive_volume + volume * accepted as f64;
        self.stacks.insert(
            item_id.clone(),
            ItemStack {
                item_id,
                quantity: current + accepted,
                weight_per_unit: weight,
                volume_per_unit: volume,
            },
        );
        Ok(quantity - accepted)
    }
    pub fn add_instance(
        &mut self,
        instance: ItemInstance,
        template: &ItemTemplate,
    ) -> Result<(), EngineError> {
        if instance.template_id != template.id {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                "instance does not belong to the supplied template",
            ));
        }
        if self.instances.contains_key(&instance.instance_id) {
            return Err(EngineError::validation(
                "ITEM_INSTANCE_EXISTS",
                "an item with this instance id already exists",
            ));
        }
        self.ensure_capacity(instance.weight, instance.volume, true)?;
        let mut instance = instance;
        if instance.owner.is_none() {
            instance.owner = self.owner.clone();
        }
        if matches!(
            template.binding,
            BindingRule::OnPickup | BindingRule::Character
        ) && instance.bound_to.is_none()
        {
            instance.bound_to = self.owner.clone();
        }
        self.used_weight += instance.weight;
        self.used_volume += instance.volume;
        self.instances
            .insert(instance.instance_id.clone(), instance);
        Ok(())
    }
    pub fn create_container(
        &mut self,
        id: impl Into<String>,
        limits: InventoryLimits,
    ) -> Result<(), EngineError> {
        let id = id.into();
        NamespacedId::parse(&id)?;
        limits.validate()?;
        if self.containers.contains_key(&id) {
            return Err(EngineError::validation(
                "INVENTORY_CONTAINER_EXISTS",
                "container id already exists",
            ));
        }
        self.ensure_capacity(0.0, 0.0, true)?;
        self.containers.insert(
            id.clone(),
            ItemContainer {
                id,
                limits,
                inventory: Box::new(Inventory::with_limits(limits)),
            },
        );
        Ok(())
    }
    pub fn create_container_for_instance(
        &mut self,
        instance_id: &str,
        template: &ItemTemplate,
    ) -> Result<(), EngineError> {
        if template.container_limits.is_none() {
            return Err(EngineError::validation(
                "INVENTORY_ITEM_NOT_CONTAINER",
                "item template does not define container capacity",
            ));
        }
        template
            .container_limits
            .expect("checked above")
            .validate()?;
        let instance = self.instances.get(instance_id).ok_or_else(|| {
            EngineError::validation(
                "INVENTORY_INSTANCE_UNKNOWN",
                format!("item instance {instance_id} does not exist"),
            )
        })?;
        if instance.template_id != template.id {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                "instance does not belong to the supplied template",
            ));
        }
        if self.containers.contains_key(instance_id) {
            return Err(EngineError::validation(
                "INVENTORY_CONTAINER_EXISTS",
                "container id already exists",
            ));
        }
        let limits = template.container_limits.expect("checked above");
        self.containers.insert(
            instance_id.to_owned(),
            ItemContainer {
                id: instance_id.to_owned(),
                limits,
                inventory: Box::new(Inventory::with_limits(limits)),
            },
        );
        Ok(())
    }
    pub fn container(&self, id: &str) -> Option<&ItemContainer> {
        self.containers.get(id)
    }
    pub fn container_mut(&mut self, id: &str) -> Option<&mut ItemContainer> {
        self.containers.get_mut(id)
    }
    pub fn instance(&self, id: &str) -> Option<&ItemInstance> {
        self.instances.get(id)
    }
    pub fn instance_mut(&mut self, id: &str) -> Option<&mut ItemInstance> {
        self.instances.get_mut(id)
    }
    pub fn remove_instance(&mut self, id: &str) -> Result<ItemInstance, EngineError> {
        if self
            .containers
            .get(id)
            .is_some_and(|container| !container.inventory.is_empty())
        {
            return Err(EngineError::validation(
                "INVENTORY_CONTAINER_NOT_EMPTY",
                "a container item cannot be removed while it still contains items",
            ));
        }
        let instance = self.instances.remove(id).ok_or_else(|| {
            EngineError::validation(
                "INVENTORY_INSTANCE_UNKNOWN",
                format!("item instance {id} does not exist"),
            )
        })?;
        self.containers.remove(id);
        self.used_weight = (self.used_weight - instance.weight).max(0.0);
        self.used_volume = (self.used_volume - instance.volume).max(0.0);
        Ok(instance)
    }
    pub fn transfer_instance_to(
        &mut self,
        id: &str,
        target: &mut Inventory,
    ) -> Result<(), EngineError> {
        let item = self.instances.get(id).ok_or_else(|| {
            EngineError::validation(
                "INVENTORY_INSTANCE_UNKNOWN",
                format!("item instance {id} does not exist"),
            )
        })?;
        if item.bound_to.is_some() && item.bound_to.as_deref() != target.owner() {
            return Err(EngineError::validation(
                "INVENTORY_ITEM_BOUND",
                "bound item cannot be transferred to another owner",
            ));
        }
        if target.instances.contains_key(id) {
            return Err(EngineError::validation(
                "ITEM_INSTANCE_EXISTS",
                "target already contains this item instance",
            ));
        }
        if target.containers.contains_key(id) {
            return Err(EngineError::validation(
                "INVENTORY_CONTAINER_EXISTS",
                "target already contains a container with this instance id",
            ));
        }
        let nested_weight = self
            .containers
            .get(id)
            .map_or(0.0, |container| container.inventory.total_used_weight());
        let nested_volume = self
            .containers
            .get(id)
            .map_or(0.0, |container| container.inventory.total_used_volume());
        target.ensure_capacity(
            item.weight + nested_weight,
            item.volume + nested_volume,
            true,
        )?;
        let mut item = self.instances.remove(id).expect("item was checked above");
        item.owner = target.owner.clone();
        self.used_weight = (self.used_weight - item.weight).max(0.0);
        self.used_volume = (self.used_volume - item.volume).max(0.0);
        target.used_weight += item.weight;
        target.used_volume += item.volume;
        target.instances.insert(id.to_string(), item);
        if let Some(mut container) = self.containers.remove(id) {
            container.inventory.set_owner(target.owner.clone());
            target.containers.insert(id.to_string(), container);
        }
        Ok(())
    }
    pub fn transfer_instance_to_with_template(
        &mut self,
        id: &str,
        template: &ItemTemplate,
        target: &mut Inventory,
    ) -> Result<(), EngineError> {
        let item = self.instances.get(id).ok_or_else(|| {
            EngineError::validation(
                "INVENTORY_INSTANCE_UNKNOWN",
                format!("item instance {id} does not exist"),
            )
        })?;
        if item.template_id != template.id {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                "instance does not belong to the supplied template",
            ));
        }
        self.transfer_instance_to(id, target)
    }
    pub fn transfer_stack_to(
        &mut self,
        item_id: &str,
        quantity: u32,
        max_stack: u32,
        target: &mut Inventory,
    ) -> Result<u32, EngineError> {
        if quantity == 0 {
            return Err(invalid_quantity(
                "transfer quantity must be greater than zero",
            ));
        }
        let available = self.quantity(item_id);
        if available < quantity {
            return Err(EngineError::validation(
                "INVENTORY_ITEM_INSUFFICIENT",
                "source inventory has insufficient quantity",
            ));
        }
        let source = self.stacks.get(item_id).ok_or_else(|| {
            EngineError::validation(
                "INVENTORY_ITEM_INSUFFICIENT",
                "source inventory has insufficient quantity",
            )
        })?;
        let weight = source.weight_per_unit;
        let volume = source.volume_per_unit;
        let remainder = target.add_stack_with_dimensions(
            item_id.to_owned(),
            quantity,
            max_stack,
            weight,
            volume,
        )?;
        let moved = quantity - remainder;
        if moved > 0 {
            self.remove(item_id, moved)?;
        }
        Ok(remainder)
    }
    pub fn transfer_stack_with_template(
        &mut self,
        template: &ItemTemplate,
        quantity: u32,
        target: &mut Inventory,
    ) -> Result<u32, EngineError> {
        if quantity == 0 {
            return Err(invalid_quantity(
                "transfer quantity must be greater than zero",
            ));
        }
        if self.quantity(template.id()) < quantity {
            return Err(EngineError::validation(
                "INVENTORY_ITEM_INSUFFICIENT",
                "source inventory has insufficient quantity",
            ));
        }
        if let Some(stack) = self.stacks.get(template.id())
            && ((stack.weight_per_unit != 0.0 && stack.weight_per_unit != template.weight)
                || (stack.volume_per_unit != 0.0 && stack.volume_per_unit != template.volume))
        {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                "stack dimensions do not match the supplied item template",
            ));
        }
        let remainder = target.add_from_template(template, quantity)?;
        let moved = quantity - remainder;
        if moved > 0 {
            self.remove_from_template(template, moved)?;
        }
        Ok(remainder)
    }
    pub fn consume(&mut self, item_id: &str, quantity: u32) -> Result<(), EngineError> {
        self.remove(item_id, quantity)
    }
    pub fn consume_from_template(
        &mut self,
        template: &ItemTemplate,
        quantity: u32,
    ) -> Result<(), EngineError> {
        self.remove_from_template(template, quantity)
    }
    pub fn remove_from_template(
        &mut self,
        template: &ItemTemplate,
        quantity: u32,
    ) -> Result<(), EngineError> {
        if let Some(stack) = self.stacks.get(template.id())
            && ((stack.weight_per_unit != 0.0 && stack.weight_per_unit != template.weight)
                || (stack.volume_per_unit != 0.0 && stack.volume_per_unit != template.volume))
        {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                "stack dimensions do not match the supplied item template",
            ));
        }
        self.remove(template.id(), quantity)?;
        Ok(())
    }
    pub fn destroy_instance(&mut self, id: &str) -> Result<(), EngineError> {
        self.remove_instance(id).map(|_| ())
    }
    pub fn destroy_instance_with_template(
        &mut self,
        id: &str,
        template: &ItemTemplate,
    ) -> Result<(), EngineError> {
        let instance = self.instances.get(id).ok_or_else(|| {
            EngineError::validation(
                "INVENTORY_INSTANCE_UNKNOWN",
                format!("item instance {id} does not exist"),
            )
        })?;
        if instance.template_id != template.id {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_MISMATCH",
                "instance does not belong to the supplied template",
            ));
        }
        self.remove_instance(id)?;
        Ok(())
    }
    pub fn remove(&mut self, item_id: &str, quantity: u32) -> Result<(), EngineError> {
        NamespacedId::parse(item_id)?;
        if quantity == 0 {
            return Err(invalid_quantity(
                "item remove quantity must be greater than zero",
            ));
        }
        let current = self.quantity(item_id);
        if current < quantity {
            return Err(EngineError::validation(
                "INVENTORY_ITEM_INSUFFICIENT",
                format!("item {item_id} has insufficient quantity"),
            ));
        }
        if let Some(stack) = self.stacks.get(item_id) {
            self.used_weight =
                (self.used_weight - stack.weight_per_unit * quantity as f64).max(0.0);
            self.used_volume =
                (self.used_volume - stack.volume_per_unit * quantity as f64).max(0.0);
        }
        let next = current - quantity;
        if next == 0 {
            self.stacks.remove(item_id);
        } else if let Some(stack) = self.stacks.get_mut(item_id) {
            stack.quantity = next;
        }
        Ok(())
    }
    pub fn quantity(&self, item_id: &str) -> u32 {
        self.stacks
            .get(item_id)
            .map(ItemStack::quantity)
            .unwrap_or_default()
    }
    pub fn is_empty(&self) -> bool {
        self.stacks.is_empty()
            && self.instances.is_empty()
            && self
                .containers
                .values()
                .all(|container| container.inventory.is_empty())
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        self.limits.validate()?;
        if self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.trim().is_empty())
            || !self.used_weight.is_finite()
            || self.used_weight < 0.0
            || !self.used_volume.is_finite()
            || self.used_volume < 0.0
        {
            return Err(EngineError::validation(
                "INVENTORY_STATE_INVALID",
                "inventory owner and usage totals are invalid",
            ));
        }
        let mut weight = 0.0;
        let mut volume = 0.0;
        for (id, stack) in &self.stacks {
            NamespacedId::parse(id)?;
            if stack.item_id != *id
                || stack.quantity == 0
                || !stack.weight_per_unit.is_finite()
                || stack.weight_per_unit < 0.0
                || !stack.volume_per_unit.is_finite()
                || stack.volume_per_unit < 0.0
            {
                return Err(EngineError::validation(
                    "INVENTORY_STACK_INVALID",
                    format!("inventory stack {id} is invalid"),
                ));
            }
            weight += stack.weight_per_unit * stack.quantity as f64;
            volume += stack.volume_per_unit * stack.quantity as f64;
        }
        for (id, instance) in &self.instances {
            NamespacedId::parse(id)?;
            NamespacedId::parse(&instance.template_id)?;
            if instance.instance_id != *id
                || !instance.weight.is_finite()
                || instance.weight < 0.0
                || !instance.volume.is_finite()
                || instance.volume < 0.0
                || instance
                    .durability
                    .is_some_and(|value| !value.is_finite() || value < 0.0)
            {
                return Err(EngineError::validation(
                    "INVENTORY_INSTANCE_INVALID",
                    format!("inventory instance {id} is invalid"),
                ));
            }
            weight += instance.weight;
            volume += instance.volume;
        }
        if (weight - self.used_weight).abs() > 0.000_001
            || (volume - self.used_volume).abs() > 0.000_001
        {
            return Err(EngineError::validation(
                "INVENTORY_TOTALS_MISMATCH",
                "inventory usage totals do not match stored stacks and instances",
            ));
        }
        for (id, container) in &self.containers {
            NamespacedId::parse(id)?;
            if container.id != *id {
                return Err(EngineError::validation(
                    "INVENTORY_CONTAINER_INVALID",
                    format!("container key {id} does not match its ID"),
                ));
            }
            container.limits.validate()?;
            container.inventory.validate()?;
        }
        Ok(())
    }
    pub fn stacks(&self) -> impl Iterator<Item = &ItemStack> {
        self.stacks.values()
    }
    pub fn instances(&self) -> impl Iterator<Item = &ItemInstance> {
        self.instances.values()
    }
    pub fn containers(&self) -> impl Iterator<Item = &ItemContainer> {
        self.containers.values()
    }
    pub fn weight(&self, templates: &BTreeMap<String, ItemTemplate>) -> f64 {
        self.stacks
            .values()
            .map(|s| {
                templates
                    .get(&s.item_id)
                    .map_or(s.weight_per_unit, |t| t.weight)
                    * s.quantity as f64
            })
            .sum::<f64>()
            + self
                .instances
                .values()
                .map(|i| templates.get(&i.template_id).map_or(i.weight, |t| t.weight))
                .sum::<f64>()
            + self
                .containers
                .values()
                .map(|c| c.inventory.weight(templates))
                .sum::<f64>()
    }
    pub fn volume(&self, templates: &BTreeMap<String, ItemTemplate>) -> f64 {
        self.stacks
            .values()
            .map(|s| {
                templates
                    .get(&s.item_id)
                    .map_or(s.volume_per_unit, |t| t.volume)
                    * s.quantity as f64
            })
            .sum::<f64>()
            + self
                .instances
                .values()
                .map(|i| templates.get(&i.template_id).map_or(i.volume, |t| t.volume))
                .sum::<f64>()
            + self
                .containers
                .values()
                .map(|c| c.inventory.volume(templates))
                .sum::<f64>()
    }
    fn total_used_weight(&self) -> f64 {
        self.used_weight
            + self
                .containers
                .values()
                .map(|container| container.inventory.total_used_weight())
                .sum::<f64>()
    }
    fn total_used_volume(&self) -> f64 {
        self.used_volume
            + self
                .containers
                .values()
                .map(|container| container.inventory.total_used_volume())
                .sum::<f64>()
    }
    fn ensure_capacity(&self, weight: f64, volume: f64, new_slot: bool) -> Result<(), EngineError> {
        self.limits.validate()?;
        if new_slot
            && self
                .limits
                .max_slots
                .is_some_and(|max| self.slot_count() >= max)
        {
            return Err(EngineError::validation(
                "INVENTORY_CAPACITY_EXCEEDED",
                "inventory slot limit exceeded",
            ));
        }
        if !weight.is_finite() || !volume.is_finite() {
            return Err(EngineError::validation(
                "INVENTORY_CAPACITY_EXCEEDED",
                "item dimensions must be finite",
            ));
        }
        if self
            .limits
            .max_weight
            .is_some_and(|max| self.total_used_weight() + weight > max)
        {
            return Err(EngineError::validation(
                "INVENTORY_WEIGHT_LIMIT",
                "inventory weight limit exceeded",
            ));
        }
        if self
            .limits
            .max_volume
            .is_some_and(|max| self.total_used_volume() + volume > max)
        {
            return Err(EngineError::validation(
                "INVENTORY_VOLUME_LIMIT",
                "inventory volume limit exceeded",
            ));
        }
        Ok(())
    }
}

fn invalid_quantity(message: &str) -> EngineError {
    EngineError::validation("INVENTORY_QUANTITY_INVALID", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_enforce_weight_volume_and_slot_limits() {
        let limits = InventoryLimits::new(Some(5.0), Some(3.0), Some(2)).unwrap();
        let mut inventory = Inventory::with_limits(limits);
        let potion = ItemTemplate::new("test:potion", 10)
            .unwrap()
            .with_dimensions(1.0, 0.5)
            .unwrap();
        assert_eq!(inventory.add_from_template(&potion, 5).unwrap(), 0);
        assert_eq!(
            inventory.add_from_template(&potion, 1).unwrap_err().code(),
            "INVENTORY_WEIGHT_LIMIT"
        );
        let key = ItemTemplate::new("test:key", 1).unwrap();
        assert_eq!(inventory.add_from_template(&key, 1).unwrap(), 0);
        let other = ItemTemplate::new("test:gem", 1).unwrap();
        assert_eq!(
            inventory.add_from_template(&other, 1).unwrap_err().code(),
            "INVENTORY_CAPACITY_EXCEEDED"
        );
    }

    #[test]
    fn instances_bind_to_owner_and_cannot_be_transferred() {
        let template = ItemTemplate::new("test:relic", 1)
            .unwrap()
            .with_binding(BindingRule::OnPickup);
        let mut source = Inventory::new();
        source.set_owner(Some("entity:hero".into()));
        let instance = ItemInstance::new("instance:relic_1", &template, None).unwrap();
        source.add_instance(instance, &template).unwrap();
        let mut target = Inventory::new();
        target.set_owner(Some("entity:merchant".into()));
        assert_eq!(
            source
                .transfer_instance_to("instance:relic_1", &mut target)
                .unwrap_err()
                .code(),
            "INVENTORY_ITEM_BOUND"
        );
        assert!(source.instance("instance:relic_1").is_some());
    }

    #[test]
    fn nested_containers_and_instance_durability_serialize() {
        let template = ItemTemplate::new("test:tool", 1)
            .unwrap()
            .with_durability(10.0)
            .unwrap();
        let mut inventory = Inventory::new();
        inventory
            .create_container("container:pack", InventoryLimits::default())
            .unwrap();
        let mut item = ItemInstance::new("instance:tool", &template, None).unwrap();
        assert!(!item.damage(3.0).unwrap());
        inventory.add_instance(item, &template).unwrap();
        let restored: Inventory =
            serde_json::from_str(&serde_json::to_string(&inventory).unwrap()).unwrap();
        assert!(restored.container("container:pack").is_some());
        assert_eq!(
            restored.instance("instance:tool").unwrap().durability(),
            Some(7.0)
        );
    }

    #[test]
    fn container_template_attaches_limited_nested_inventory_to_instance() {
        let limits = InventoryLimits::new(Some(2.0), None, Some(1)).unwrap();
        let template = ItemTemplate::new("test:backpack", 1)
            .unwrap()
            .as_container(limits);
        let mut inventory = Inventory::new();
        inventory
            .add_instance(
                ItemInstance::new("instance:backpack", &template, None).unwrap(),
                &template,
            )
            .unwrap();
        inventory
            .create_container_for_instance("instance:backpack", &template)
            .unwrap();
        let nested = inventory
            .container_mut("instance:backpack")
            .unwrap()
            .inventory_mut();
        let stone = ItemTemplate::new("test:stone", 5)
            .unwrap()
            .with_dimensions(1.0, 0.0)
            .unwrap();
        nested.add_from_template(&stone, 2).unwrap();
        assert_eq!(
            nested.add_from_template(&stone, 1).unwrap_err().code(),
            "INVENTORY_WEIGHT_LIMIT"
        );
        assert_eq!(inventory.slot_count(), 1);
    }

    #[test]
    fn parent_weight_limit_includes_nested_container_contents() {
        let parent_limits = InventoryLimits::new(Some(2.0), None, None).unwrap();
        let child_limits = InventoryLimits::new(Some(5.0), None, None).unwrap();
        let backpack = ItemTemplate::new("test:backpack", 1)
            .unwrap()
            .with_dimensions(1.0, 0.0)
            .unwrap()
            .as_container(child_limits);
        let stone = ItemTemplate::new("test:stone", 5)
            .unwrap()
            .with_dimensions(1.0, 0.0)
            .unwrap();
        let mut inventory = Inventory::with_limits(parent_limits);
        inventory
            .add_instance(
                ItemInstance::new("instance:backpack", &backpack, None).unwrap(),
                &backpack,
            )
            .unwrap();
        inventory
            .create_container_for_instance("instance:backpack", &backpack)
            .unwrap();
        inventory
            .container_mut("instance:backpack")
            .unwrap()
            .inventory_mut()
            .add_from_template(&stone, 1)
            .unwrap();
        assert_eq!(
            inventory.add_from_template(&stone, 1).unwrap_err().code(),
            "INVENTORY_WEIGHT_LIMIT"
        );
    }

    #[test]
    fn consuming_and_transferring_weighted_stacks_updates_capacity() {
        let limits = InventoryLimits::new(Some(3.0), None, None).unwrap();
        let stone = ItemTemplate::new("test:stone", 5)
            .unwrap()
            .with_dimensions(1.0, 0.5)
            .unwrap();
        let mut source = Inventory::with_limits(limits);
        source.add_from_template(&stone, 2).unwrap();
        source.consume("test:stone", 1).unwrap();
        source.add_from_template(&stone, 2).unwrap();
        assert_eq!(
            source.add_from_template(&stone, 1).unwrap_err().code(),
            "INVENTORY_WEIGHT_LIMIT"
        );

        let mut target = Inventory::with_limits(limits);
        assert_eq!(
            source
                .transfer_stack_to("test:stone", 2, 5, &mut target)
                .unwrap(),
            0
        );
        assert_eq!(source.quantity("test:stone"), 1);
        assert_eq!(target.quantity("test:stone"), 2);
        assert_eq!(
            target.add_from_template(&stone, 2).unwrap_err().code(),
            "INVENTORY_WEIGHT_LIMIT"
        );
    }

    #[test]
    fn container_instances_cannot_be_removed_with_contents_and_transfer_as_a_unit() {
        let limits = InventoryLimits::new(Some(10.0), None, Some(4)).unwrap();
        let backpack = ItemTemplate::new("test:backpack", 1)
            .unwrap()
            .with_dimensions(1.0, 0.0)
            .unwrap()
            .as_container(limits);
        let stone = ItemTemplate::new("test:stone", 5)
            .unwrap()
            .with_dimensions(1.0, 0.0)
            .unwrap();
        let mut source = Inventory::new();
        source
            .add_instance(
                ItemInstance::new("instance:pack", &backpack, None).unwrap(),
                &backpack,
            )
            .unwrap();
        source
            .create_container_for_instance("instance:pack", &backpack)
            .unwrap();
        source
            .container_mut("instance:pack")
            .unwrap()
            .inventory_mut()
            .add_from_template(&stone, 2)
            .unwrap();
        assert_eq!(
            source.remove_instance("instance:pack").unwrap_err().code(),
            "INVENTORY_CONTAINER_NOT_EMPTY"
        );

        let mut target =
            Inventory::with_limits(InventoryLimits::new(Some(3.0), None, Some(1)).unwrap());
        source
            .transfer_instance_to("instance:pack", &mut target)
            .unwrap();
        assert!(source.instance("instance:pack").is_none());
        assert!(target.instance("instance:pack").is_some());
        assert_eq!(
            target
                .container("instance:pack")
                .unwrap()
                .inventory()
                .quantity("test:stone"),
            2
        );
        assert_eq!(
            target.weight(&BTreeMap::from([
                ("test:backpack".into(), backpack.clone()),
                ("test:stone".into(), stone.clone()),
            ])),
            3.0
        );
    }
}
