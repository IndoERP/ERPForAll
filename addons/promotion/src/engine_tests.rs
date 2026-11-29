// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, reason = "test assertions")]
use super::*;
use erp_sdk::serde_json::json;

fn basket() -> Cart {
    Cart::parse(&json!({"company_id":1,"store_code":"MAIN","currency_id":1,"date":"2026-11-29","rounding":"1","member":false,"offline":false,"lines":[{"key":"a","product_id":9,"qty":"1","unit_price":"100000"}],"payments":[]}).to_string()).unwrap()
}
fn promo(kind: Kind) -> Rule {
    Rule {
        id: 1,
        campaign_id: 2,
        version: "v1".into(),
        kind,
        name: "Demo".into(),
        products: vec![9],
        ..Default::default()
    }
}
#[test]
fn compounded_discounts_and_nonstackable_conflict() {
    let first = Rule {
        percent: 10.into(),
        stack: true,
        ..promo(Kind::Percent)
    };
    let second = Rule {
        id: 2,
        percent: 20.into(),
        stack: true,
        ..first.clone()
    };
    let competing = Rule {
        id: 3,
        percent: 90.into(),
        stack: false,
        ..first.clone()
    };
    let quote = evaluate(&basket(), vec![second, competing, first]).unwrap();
    assert_eq!(quote.total, Decimal::from(72_000));
    assert_eq!(quote.applications.len(), 2);
    assert_eq!(quote.rejected[0].rule_id, 3);
}
#[test]
fn tier_and_quota_apply_to_eligible_units_only() {
    let mut cart = basket();
    cart.lines[0].qty = 3.into();
    let low = Rule {
        min_qty: 1.into(),
        fixed: 500.into(),
        ..promo(Kind::Fixed)
    };
    let high = Rule {
        id: 2,
        min_qty: 3.into(),
        fixed: 1000.into(),
        quantity_limit: 2.into(),
        ..low.clone()
    };
    let quote = evaluate(&cart, vec![low, high]).unwrap();
    assert_eq!(quote.discount, 2000.into());
    assert_eq!(quote.applications[0].rule_id, 2);
}
#[test]
fn buy_and_spend_award_a_distinct_product() {
    for (kind, expected) in [(Kind::Buy, 2), (Kind::Spend, 1)] {
        let mut cart = basket();
        cart.lines[0].qty = 5.into();
        let rule = Rule {
            min_qty: 2.into(),
            minimum: 200_000.into(),
            gift_id: Some(11),
            gift_qty: 1.into(),
            ..promo(kind)
        };
        let quote = evaluate(&cart, vec![rule]).unwrap();
        assert_eq!(quote.gifts[0].product_id, 11);
        assert_eq!(quote.gifts[0].qty, Decimal::from(expected));
        assert_eq!(quote.lines[0].net, 500_000.into());
    }
}
#[test]
fn member_code_and_split_tender_are_independent() {
    let mut cart = basket();
    let member = Rule {
        percent: 20.into(),
        code: "VIP".into(),
        ..promo(Kind::Member)
    };
    assert!(
        evaluate(&cart, vec![member.clone()])
            .unwrap()
            .applications
            .is_empty()
    );
    cart.member = true;
    cart.code = "VIP".into();
    assert_eq!(
        evaluate(&cart, vec![member]).unwrap().discount,
        20_000.into()
    );
    let tender = Rule {
        percent: 10.into(),
        methods: vec!["QRIS".into()],
        products: vec![],
        any_product: true,
        ..promo(Kind::Payment)
    };
    cart.payments = vec![
        Tender {
            method: "QRIS".into(),
            amount: 30_000.into(),
        },
        Tender {
            method: "CASH".into(),
            amount: 70_000.into(),
        },
    ];
    assert_eq!(
        evaluate(&cart, vec![tender]).unwrap().discount,
        3_000.into()
    );
}
#[test]
fn paying_the_discounted_total_reproduces_the_quote_for_single_and_split_tenders() {
    let mut cart = basket();
    let offer = Rule {
        any_product: true,
        percent: 10.into(),
        methods: vec!["QRIS".into()],
        ..promo(Kind::Payment)
    };
    for (cash, deposit, settled, expected) in
        [(0, 100000, 90000, 10000), (70000, 30000, 27000, 3000)]
    {
        for qris in [deposit, settled] {
            cart.payments = vec![
                Tender {
                    method: "CASH".into(),
                    amount: cash.into(),
                },
                Tender {
                    method: "QRIS".into(),
                    amount: qris.into(),
                },
            ];
            assert_eq!(
                evaluate(&cart, vec![offer.clone()]).unwrap().discount,
                Decimal::from(expected)
            );
        }
    }
}

#[test]
fn offline_skips_shared_quota_and_same_rank_has_a_stable_winner() {
    let mut cart = basket();
    cart.offline = true;
    let limited = Rule {
        percent: 80.into(),
        uses_limit: 2,
        ..promo(Kind::Percent)
    };
    let low = Rule {
        id: 2,
        percent: 5.into(),
        uses_limit: 0,
        ..limited.clone()
    };
    let high = Rule {
        id: 3,
        percent: 30.into(),
        ..low.clone()
    };
    let q = evaluate(&cart, vec![high, limited, low]).unwrap();
    assert_eq!(q.applications[0].rule_id, 2);
    assert_eq!(q.total, 95_000.into());
}

#[test]
fn tender_offer_spreads_discount_across_the_purchased_lines() {
    let mut cart = basket();
    cart.lines[0].unit_price = 80000.into();
    cart.lines.push(Item {
        key: "b".into(),
        product_id: 12,
        qty: 1.into(),
        unit_price: 20000.into(),
    });
    cart.payments.push(Tender {
        method: "QRIS".into(),
        amount: 50000.into(),
    });
    let q = evaluate(
        &cart,
        vec![Rule {
            any_product: true,
            percent: 10.into(),
            methods: vec!["QRIS".into()],
            ..promo(Kind::Payment)
        }],
    )
    .unwrap();
    assert_eq!(q.lines[0].discount, 4000.into());
    assert_eq!(q.lines[1].discount, 1000.into());
    assert_eq!(q.total, 95000.into());
}
#[test]
fn duplicate_cart_keys_and_negative_amounts_are_rejected() {
    let mut payload = json!({"company_id":1,"store_code":"MAIN","currency_id":1,"date":"2026-11-29","rounding":"1","member":false,"offline":false,"lines":[{"key":"line","product_id":1,"qty":"1","unit_price":"-1"}],"payments":[]});
    assert!(Cart::parse(&payload.to_string()).is_err());
    payload["lines"][0]["unit_price"] = json!("12000");
    let duplicate = payload["lines"][0].clone();
    payload["lines"].as_array_mut().unwrap().push(duplicate);
    assert!(Cart::parse(&payload.to_string()).is_err());
}

#[test]
fn fixed_discount_is_per_unit_and_clamped_to_the_currency_cap_and_line_price() {
    let mut cart = basket();
    cart.lines[0].qty = 3.into();
    cart.lines[0].unit_price = 20.into();
    let mut rule = Rule {
        fixed: 50.into(),
        max_discount: Decimal::new(249, 1),
        ..promo(Kind::Fixed)
    };
    let capped = evaluate(&cart, vec![rule.clone()]).unwrap();
    assert_eq!(capped.discount, 24.into());
    assert_eq!(capped.total, 36.into());
    rule.max_discount = Decimal::ZERO;
    let free = evaluate(&cart, vec![rule]).unwrap();
    assert_eq!(free.discount, 60.into());
    assert_eq!(free.total, Decimal::ZERO);
}

#[test]
fn gifts_with_a_tender_condition_require_a_positive_matching_payment() {
    for kind in [Kind::Buy, Kind::Spend] {
        let rule = Rule {
            methods: vec!["QRIS".into()],
            min_qty: 1.into(),
            minimum: 100000.into(),
            gift_id: Some(22),
            gift_qty: 1.into(),
            ..promo(kind)
        };
        let mut cart = basket();
        cart.payments = vec![
            Tender {
                method: "CASH".into(),
                amount: 100000.into(),
            },
            Tender {
                method: "QRIS".into(),
                amount: Decimal::ZERO,
            },
        ];
        let wrong_tender = evaluate(&cart, vec![rule.clone()]).unwrap();
        assert!(wrong_tender.gifts.is_empty());
        cart.payments[0].amount = 80000.into();
        cart.payments[1].amount = 20000.into();
        let paid = evaluate(&cart, vec![rule]).unwrap();
        assert_eq!(paid.gifts.len(), 1);
        assert_eq!(paid.gifts[0].product_id, 22);
    }
}

#[test]
fn a_frozen_definition_keeps_its_price_and_allocations_and_validates_its_version() {
    let definition = json!({
        "id": 3, "campaign_id": 2, "name": "TEN", "kind":"percent", "sequence":1, "stack":false,
        "products": [9], "any_product":false, "min_qty":"0", "minimum":"0", "fixed":"0",
        "percent":"10", "max_discount":"0", "code":"", "member_only":false, "methods":[],
        "uses_limit":5, "quantity_limit":"2", "gift_id":null, "gift_qty":"0"
    });
    let hash = version(&definition);
    assert_eq!(hash.len(), 64);
    let mut snapshot = json!({"definition":definition,"version":hash,"quantity_used":"1","uses":2});
    let q = evaluate(&basket(), vec![Rule::from_snapshot(&snapshot).unwrap()]).unwrap();
    let applied = &q.applications[0];
    assert_eq!(applied.definition, definition);
    assert_eq!(applied.detail["version"], hash);
    assert_eq!(applied.detail["qty_remaining"], "0");
    assert_eq!(applied.detail["uses_remaining"], 2);
    assert_eq!(applied.detail["allocations"][0]["product_id"], 9);
    assert_eq!(applied.detail["allocations"][0]["discount"], "10000");
    snapshot["uses"] = json!(3);
    assert!(Rule::from_snapshot(&snapshot).is_ok());
    snapshot["definition"]["percent"] = json!("12");
    assert!(Rule::from_snapshot(&snapshot).is_err());
    assert_ne!(version(&snapshot["definition"]), hash);
}
