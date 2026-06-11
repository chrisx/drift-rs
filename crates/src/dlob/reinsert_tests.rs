use solana_pubkey::Pubkey;

use super::{
    util::{compare_user_orders_at_slot, order_hash, OrderDelta},
    Direction, OrderKind, Orderbook, DLOB,
};
use crate::types::{accounts::User, MarketId, MarketType, Order, OrderStatus, OrderType};

fn create_limit_order(order_id: u32, direction: Direction, slot: u64) -> Order {
    Order {
        order_id,
        user_order_id: 7,
        order_type: OrderType::Limit,
        direction,
        base_asset_amount: 100,
        price: 100_000,
        auction_start_price: 90_000,
        auction_end_price: 100_000,
        auction_duration: 10,
        slot,
        market_index: 0,
        market_type: MarketType::Perp,
        max_ts: 0,
        status: OrderStatus::Open,
        ..Default::default()
    }
}

fn user_with_order(order: Order) -> User {
    let mut user = User::default();
    user.orders[0] = order;
    user
}

fn apply_user_update(dlob: &DLOB, user: Pubkey, slot: u64, old_user: &User, new_user: &User) {
    let (_, deltas) = compare_user_orders_at_slot(user, old_user, new_user, slot);
    for delta in deltas {
        match delta {
            OrderDelta::Create { order } => dlob.insert_order(&user, slot, order),
            OrderDelta::Remove { order } => dlob.remove_order(&user, slot, order),
        }
    }
}

fn replacement_deltas(old_order: Order, new_order: Order, slot: u64) -> Vec<OrderDelta> {
    let user = Pubkey::new_unique();
    let old_user = user_with_order(old_order);
    let new_user = user_with_order(new_order);
    compare_user_orders_at_slot(user, &old_user, &new_user, slot).1
}

fn assert_remove_then_create(deltas: &[OrderDelta], order_id: u32) {
    assert_eq!(
        deltas.len(),
        2,
        "placement-affecting updates must remove the old placement before creating the new one"
    );
    match &deltas[0] {
        OrderDelta::Remove { order } => assert_eq!(order.order_id, order_id),
        other => panic!("first delta should remove the old order, got {other:?}"),
    }
    match &deltas[1] {
        OrderDelta::Create { order } => assert_eq!(order.order_id, order_id),
        other => panic!("second delta should create the updated order, got {other:?}"),
    }
}

fn init_book(dlob: &DLOB) {
    dlob.markets.entry(MarketId::perp(0)).or_insert(Orderbook {
        market: MarketId::perp(0),
        market_tick_size: 1,
        ..Default::default()
    });
}

#[test]
fn same_logical_order_auction_completion_reinserts_without_stale_market_entry() {
    let dlob = DLOB::default();
    let user = Pubkey::new_unique();
    let slot = 100;
    init_book(&dlob);

    let old_order = create_limit_order(1, Direction::Long, slot);
    let old_user = user_with_order(old_order);
    apply_user_update(&dlob, user, slot, &User::default(), &old_user);

    {
        let book = dlob.markets.get(&MarketId::perp(0)).unwrap();
        assert_eq!(book.market_orders.bids.len(), 1);
        assert_eq!(book.resting_limit_orders.bids.len(), 0);
    }

    let mut new_order = old_order;
    new_order.auction_duration = 0;
    let new_user = user_with_order(new_order);
    apply_user_update(&dlob, user, slot, &old_user, &new_user);

    let order_id = order_hash(&user, old_order.order_id);
    {
        let metadata = dlob.metadata.get(&order_id).unwrap();
        assert_eq!(metadata.kind, OrderKind::Limit);
    }
    {
        let book = dlob.markets.get(&MarketId::perp(0)).unwrap();
        assert_eq!(
            book.market_orders.bids.len(),
            0,
            "old market-order container must not retain a stale entry"
        );
        assert_eq!(
            book.resting_limit_orders.bids.len(),
            1,
            "updated order must be present only in the resting limit container"
        );
    }
}

#[test]
fn same_logical_order_price_update_reinserts() {
    let slot = 100;
    let mut old_order = create_limit_order(5, Direction::Long, slot);
    old_order.post_only = true;
    old_order.auction_duration = 0;
    old_order.auction_start_price = 0;
    old_order.auction_end_price = 0;
    old_order.price = 100;

    let mut new_order = old_order;
    new_order.price = 110;

    let deltas = replacement_deltas(old_order, new_order, slot);
    assert_remove_then_create(&deltas, 5);
}

#[test]
fn same_logical_order_auction_update_reinserts() {
    let slot = 100;
    let mut old_order = create_limit_order(5, Direction::Long, slot);
    old_order.auction_start_price = 100;
    old_order.auction_end_price = 200;

    let mut new_order = old_order;
    new_order.auction_start_price = 101;
    new_order.auction_end_price = 201;

    let deltas = replacement_deltas(old_order, new_order, slot);
    assert_remove_then_create(&deltas, 5);
}

#[test]
fn same_logical_order_size_update_does_not_reinsert() {
    let slot = 100;
    let mut old_order = create_limit_order(5, Direction::Long, slot);
    old_order.post_only = true;
    old_order.auction_duration = 0;
    old_order.auction_start_price = 0;
    old_order.auction_end_price = 0;

    let mut new_order = old_order;
    new_order.base_asset_amount = old_order.base_asset_amount / 2;

    let deltas = replacement_deltas(old_order, new_order, slot);
    assert_eq!(
        deltas.len(),
        1,
        "size-only updates should keep overwrite-only create semantics"
    );
    match &deltas[0] {
        OrderDelta::Create { order } => assert_eq!(order.order_id, 5),
        other => panic!("size-only update should only create the updated order, got {other:?}"),
    }
}

#[test]
fn same_logical_order_floating_to_fixed_reinserts_without_stale_floating_entry() {
    let dlob = DLOB::default();
    let user = Pubkey::new_unique();
    let slot = 100;
    init_book(&dlob);

    let mut old_order = create_limit_order(2, Direction::Short, slot);
    old_order.post_only = true;
    old_order.auction_duration = 0;
    old_order.auction_start_price = 0;
    old_order.auction_end_price = 0;
    old_order.oracle_price_offset = -100;
    let old_user = user_with_order(old_order);
    apply_user_update(&dlob, user, slot, &User::default(), &old_user);

    {
        let book = dlob.markets.get(&MarketId::perp(0)).unwrap();
        assert_eq!(book.floating_limit_orders.asks.len(), 1);
        assert_eq!(book.resting_limit_orders.asks.len(), 0);
    }

    let mut new_order = old_order;
    new_order.oracle_price_offset = 0;
    let new_user = user_with_order(new_order);
    apply_user_update(&dlob, user, slot, &old_user, &new_user);

    let order_id = order_hash(&user, old_order.order_id);
    {
        let metadata = dlob.metadata.get(&order_id).unwrap();
        assert_eq!(metadata.kind, OrderKind::Limit);
    }
    {
        let book = dlob.markets.get(&MarketId::perp(0)).unwrap();
        assert_eq!(
            book.floating_limit_orders.asks.len(),
            0,
            "old floating container must not retain a stale entry"
        );
        assert_eq!(
            book.resting_limit_orders.asks.len(),
            1,
            "updated fixed order must be present only in the resting limit container"
        );
    }
}
