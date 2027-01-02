// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::*;

fn assert_refused(budgets: &Budgets, cost: Cost, now: u64, delay: u64) {
    assert!(
        matches!(budgets.admit(cost, now), Err(Error::Admission { retry_after })
        if retry_after == Duration::from_millis(delay))
    );
}

#[test]
fn every_interval_budget_admits_its_full_allowance_and_resets_only_at_its_boundary() {
    // Production baseline and additional endpoint quotas; these exercise admission,
    // not live venue throughput. Official sources are recorded in docs/coverage.md.
    let cases = [
        (
            Cost {
                weight: 1,
                ..Cost::default()
            },
            2400,
            60_000,
        ),
        (
            Cost {
                ws_weight: 1,
                ..Cost::default()
            },
            2400,
            60_000,
        ),
        (
            Cost {
                orders10: 1,
                ..Cost::default()
            },
            300,
            10_000,
        ),
        (
            Cost {
                orders60: 1,
                ..Cost::default()
            },
            1200,
            60_000,
        ),
        (
            Cost {
                funding: Some(FundingQuota::Shared),
                ..Cost::default()
            },
            500,
            300_000,
        ),
        (
            Cost {
                funding: Some(FundingQuota::LargeHistory),
                ..Cost::default()
            },
            100,
            300_000,
        ),
        (
            Cost {
                history: true,
                ..Cost::default()
            },
            1000,
            300_000,
        ),
        (
            Cost {
                quote: true,
                ..Cost::default()
            },
            360,
            3_600_000,
        ),
    ];
    for (cost, capacity, window) in cases {
        // A placement counts in both order windows. To exercise the minute
        // allowance alone, give this synthetic owner no ten-second ceiling.
        let limits = if cost.orders60 > 0 {
            BudgetLimits::usdm().orders(u64::MAX, 1200)
        } else {
            BudgetLimits::usdm()
        };
        let budgets = Budgets::new(limits).unwrap();
        for _ in 0..capacity {
            budgets.admit(cost, 1000).unwrap();
        }
        assert_refused(&budgets, cost, 1000, window - 1000);
        assert_refused(&budgets, cost, window - 1, 1);
        budgets.admit(cost, window).unwrap();
        // Conversion also has a daily quota, so its remaining allowance is tested
        // separately below rather than assuming the hourly reset clears both.
        if !cost.quote {
            for _ in 1..capacity {
                budgets.admit(cost, window).unwrap();
            }
            assert_refused(&budgets, cost, window, window);
        }
    }
}

#[test]
fn conversion_hourly_reset_preserves_daily_usage_and_allows_every_remaining_quote() {
    let budgets = Budgets::new(BudgetLimits::usdm()).unwrap();
    let cost = Cost {
        quote: true,
        ..Cost::default()
    };
    for _ in 0..360 {
        budgets.admit(cost, 1000).unwrap();
    }
    assert_refused(&budgets, cost, 1000, 3_599_000);
    for _ in 0..140 {
        budgets.admit(cost, 3_600_000).unwrap();
    }
    assert_refused(&budgets, cost, 3_600_000, 82_800_000);
    assert_refused(&budgets, cost, 86_399_999, 1);
    for _ in 0..360 {
        budgets.admit(cost, 86_400_000).unwrap();
    }
    assert_refused(&budgets, cost, 86_400_000, 3_600_000);
}

#[test]
fn refusal_in_any_scope_consumes_no_capacity_in_other_scopes() {
    let scopes = [
        Cost {
            weight: 1,
            ..Cost::default()
        },
        Cost {
            ws_weight: 1,
            ..Cost::default()
        },
        // Account placement windows are one scope; they count the same orders.
        Cost {
            orders10: 1,
            orders60: 1,
            orders_day: 1,
            ..Cost::default()
        },
    ];
    for (full_scope, cost) in scopes.iter().enumerate() {
        let budgets = Budgets::new(
            BudgetLimits::usdm()
                .weight_per_minute(4)
                .ws_weight_per_minute(4)
                .orders(4, 4),
        )
        .unwrap();
        for _ in 0..4 {
            budgets.admit(*cost, 1000).unwrap();
        }
        assert!(matches!(
            budgets.admit(
                Cost {
                    weight: 1,
                    ws_weight: 1,
                    orders10: 1,
                    orders60: 1,
                    ..Cost::default()
                },
                1000
            ),
            Err(Error::Admission { .. })
        ));
        for (scope, cost) in scopes.iter().enumerate() {
            if scope != full_scope {
                for _ in 0..4 {
                    budgets.admit(*cost, 1000).unwrap();
                }
                assert!(matches!(
                    budgets.admit(*cost, 1000),
                    Err(Error::Admission { .. })
                ));
            }
        }
    }
}

#[test]
fn counter_overflow_is_refused_without_spending_other_budgets() {
    let budgets = Budgets::new(BudgetLimits::usdm().weight_per_minute(u64::MAX)).unwrap();
    budgets
        .admit(
            Cost {
                weight: u64::MAX,
                ..Cost::default()
            },
            1000,
        )
        .unwrap();
    assert_refused(
        &budgets,
        Cost {
            weight: 1,
            orders10: 1,
            ..Cost::default()
        },
        1000,
        59_000,
    );
    budgets
        .admit(
            Cost {
                orders10: 300,
                ..Cost::default()
            },
            1000,
        )
        .unwrap();
}

#[test]
fn every_download_quota_admits_its_full_calendar_quota_and_reset_together() {
    let january = 1_769_817_600_000; // 2026-01-31T00:00:00Z
    let february = january + 86_400_000;
    let budgets = Budgets::new(BudgetLimits::usdm()).unwrap();
    for (kind, capacity) in [
        (DownloadQuota::Orders, 10),
        (DownloadQuota::Trades, 5),
        (DownloadQuota::FuturesTransactions, 100),
        (DownloadQuota::CoinmOrders, 8),
        (DownloadQuota::CoinmTrades, 8),
        (DownloadQuota::PortfolioUmTransactions, 5),
        (DownloadQuota::PortfolioCmOrders, 10),
        (DownloadQuota::PortfolioCmTrades, 5),
        (DownloadQuota::PortfolioCmTransactions, 5),
    ] {
        let cost = Cost {
            download: Some(kind),
            ..Cost::default()
        };
        for _ in 0..capacity {
            budgets.admit(cost, january).unwrap();
        }
        assert_refused(&budgets, cost, january, 86_400_000);
        for _ in 0..capacity {
            budgets.admit(cost, february).unwrap();
        }
        assert!(matches!(
            budgets.admit(cost, february),
            Err(Error::Admission { .. })
        ));
    }
}
#[test]
fn transaction_history_jobs_of_both_futures_markets_share_one_monthly_quota() {
    use crate::{coinm::rest_requests as coinm, core::Request, usdm::rest_requests as usdm};
    // A job also costs IP weight, which is not this test's subject.
    fn job(request: &impl Request) -> Cost {
        Cost {
            weight: 0,
            ..request.cost_with_parameters(&BTreeMap::new()).unwrap()
        }
    }
    let budgets = Budgets::new(BudgetLimits::usdm()).unwrap();
    let shared = [
        job(&usdm::GetDownloadIdForFuturesTransactionHistory::new()),
        job(&coinm::GetDownloadIdForFuturesTransactionHistory::new()),
    ];
    for cost in std::iter::repeat_n(shared[0], 60).chain(std::iter::repeat_n(shared[1], 40)) {
        budgets.admit(cost, 1000).unwrap();
    }
    for cost in shared {
        assert!(matches!(
            budgets.admit(cost, 1000),
            Err(Error::Admission { .. })
        ));
    }
    // Order and trade history jobs of either market keep their own quotas.
    for (cost, quota) in [
        (job(&usdm::GetDownloadIdForFuturesOrderHistory::new()), 10),
        (job(&usdm::GetDownloadIdForFuturesTradeHistory::new()), 5),
        (job(&coinm::GetDownloadIdForFuturesOrderHistory::new()), 8),
        (job(&coinm::GetDownloadIdForFuturesTradeHistory::new()), 8),
    ] {
        for _ in 0..quota {
            budgets.admit(cost, 1000).unwrap();
        }
        assert!(matches!(
            budgets.admit(cost, 1000),
            Err(Error::Admission { .. })
        ));
    }
}

/// Binance documents at most two COIN-M download jobs a minute, and a ban for the third. The
/// weight of the jobs enforces that:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/account#get-download-id-for-futures-order-history>.
#[test]
fn a_third_coinm_download_job_in_one_minute_is_refused_before_it_is_sent() {
    use crate::{coinm::rest_requests as coinm, core::Request};
    let none = BTreeMap::new();
    let orders = coinm::GetDownloadIdForFuturesOrderHistory::new();
    let trades = coinm::GetDownloadIdForFuturesTradeHistory::new();
    let transactions = coinm::GetDownloadIdForFuturesTransactionHistory::new();
    let budgets = Budgets::new(BudgetLimits::coinm()).unwrap();
    for cost in [
        orders.cost_with_parameters(&none).unwrap(),
        trades.cost_with_parameters(&none).unwrap(),
    ] {
        budgets.admit(cost, 60_000).unwrap();
    }
    let third = transactions.cost_with_parameters(&none).unwrap();
    assert!(matches!(
        budgets.admit(third, 60_000),
        Err(Error::Admission { .. })
    ));
    budgets.admit(third, 120_000).unwrap();
}

#[test]
fn spot_full_weight_raw_and_connection_budgets_share_an_ip_owner() {
    let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
    for _ in 0..300 {
        budgets
            .admit(
                Cost {
                    connections: 1,
                    ..Cost::default()
                },
                0,
            )
            .unwrap();
    }
    assert_refused(
        &budgets,
        Cost {
            connections: 1,
            ..Cost::default()
        },
        0,
        300_000,
    );
    for _ in 0..300_000 {
        budgets
            .admit(
                Cost {
                    raw_requests: 1,
                    ..Cost::default()
                },
                0,
            )
            .unwrap();
    }
    assert_refused(
        &budgets,
        Cost {
            raw_requests: 1,
            ..Cost::default()
        },
        0,
        300_000,
    );
    for i in 0..6000 {
        budgets
            .admit(
                if i % 2 == 0 {
                    Cost {
                        weight: 1,
                        ..Cost::default()
                    }
                } else {
                    Cost {
                        ws_weight: 1,
                        ..Cost::default()
                    }
                },
                0,
            )
            .unwrap();
    }
    assert_refused(
        &budgets,
        Cost {
            weight: 1,
            ..Cost::default()
        },
        0,
        60_000,
    );
    assert_refused(
        &budgets.for_account(),
        Cost {
            ws_weight: 1,
            ..Cost::default()
        },
        0,
        60_000,
    );
    budgets
        .admit(
            Cost {
                weight: 1,
                ..Cost::default()
            },
            60_000,
        )
        .unwrap();
}

#[test]
fn spot_daily_order_evidence_refuses_until_the_aligned_day_boundary() {
    let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
    let mut rates = RateEvidence::default();
    rates
        .counters
        .insert("x-mbx-order-count-1d".into(), 159_999);
    budgets.observe(&rates, 0, true).unwrap();
    let cost = Cost {
        orders10: 1,
        orders_day: 1,
        ..Cost::default()
    };
    budgets.admit(cost, 0).unwrap();
    assert_refused(&budgets, cost, 10_000, 86_390_000);
    budgets.admit(cost, 86_400_000).unwrap();
}

#[test]
fn weight_refunds_never_remove_venue_evidence_or_a_new_interval_reservation() {
    let b = Budgets::new(BudgetLimits::spot().weight_per_minute(2)).unwrap();
    let c = Cost {
        weight: 1,
        ..Cost::default()
    };
    b.admit(c, 0).unwrap();
    b.admit(c, 0).unwrap();
    let mut evidence = RateEvidence::default();
    evidence.counters.insert("x-mbx-used-weight-1m".into(), 2);
    b.observe(&evidence, 0, false).unwrap();
    b.refund_weight(1, 0, false).unwrap();
    assert_refused(&b, c, 0, 60_000);
    b.admit(c, 60_000).unwrap();
    b.admit(c, 60_000).unwrap();
    // A late answer belongs to its admission interval, including on the WS API.
    b.refund_weight(1, 0, true).unwrap();
    assert_refused(&b, c, 60_000, 60_000);
}

fn stated(
    kind: &'static str,
    interval: &'static str,
    interval_num: i64,
    limit: Option<i64>,
) -> StatedLimit<'static> {
    StatedLimit {
        kind: Some(kind),
        interval: Some(interval),
        interval_num: Some(interval_num),
        limit,
    }
}

#[test]
fn a_stated_window_without_a_positive_limit_is_a_gap_and_keeps_the_previous_limit() {
    let budgets = Budgets::new(BudgetLimits::coinm()).unwrap();
    budgets
        .adopt_stated([stated("REQUEST_WEIGHT", "MINUTE", 1, Some(2))])
        .unwrap();
    for limit in [None, Some(0), Some(-1)] {
        assert!(matches!(
            budgets.adopt_stated([
                stated("REQUEST_WEIGHT", "MINUTE", 1, Some(5)),
                stated("REQUEST_WEIGHT", "MINUTE", 1, limit),
            ]),
            Err(Error::Gap(_))
        ));
    }
    let weight = Cost {
        weight: 1,
        ..Cost::default()
    };
    budgets.admit(weight, 0).unwrap();
    budgets.admit(weight, 0).unwrap();
    assert_refused(&budgets, weight, 0, 60_000);
}

#[test]
fn only_the_counted_windows_are_adopted_and_the_stricter_of_two_binds() {
    let budgets = Budgets::new(BudgetLimits::coinm()).unwrap();
    budgets
        .adopt_stated([
            stated("ORDERS", "SECOND", 1, Some(1)),
            stated("REQUEST_WEIGHT", "SECOND", 10, Some(1)),
            stated("REQUEST_WEIGHT", "MINUTE", 1, Some(4)),
            stated("REQUEST_WEIGHT", "MINUTE", 1, Some(3)),
        ])
        .unwrap();
    let order = Cost {
        weight: 1,
        orders10: 1,
        orders60: 1,
        ..Cost::default()
    };
    for _ in 0..3 {
        budgets.admit(order, 0).unwrap();
    }
    assert_refused(&budgets, order, 0, 60_000);
}

#[test]
fn a_stated_order_limit_replaces_each_order_window_and_the_stricter_of_two_binds() {
    // Options starts with a limit for ten seconds and for a minute, which a statement replaces,
    // and with none for a day, which a statement adds.
    let cases = [
        (
            "SECOND",
            10,
            Cost {
                orders10: 1,
                ..Cost::default()
            },
            10_000,
        ),
        (
            "MINUTE",
            1,
            Cost {
                orders60: 1,
                ..Cost::default()
            },
            60_000,
        ),
        (
            "DAY",
            1,
            Cost {
                orders_day: 1,
                ..Cost::default()
            },
            86_400_000,
        ),
    ];
    for (interval, interval_num, order, window) in cases {
        let budgets = Budgets::new(BudgetLimits::options()).unwrap();
        budgets
            .adopt_stated([
                stated("ORDERS", interval, interval_num, Some(3)),
                stated("ORDERS", interval, interval_num, Some(2)),
            ])
            .unwrap();
        let account = budgets.for_account();
        account.admit(order, 0).unwrap();
        account.admit(order, 0).unwrap();
        assert_refused(&account, order, 0, window);
    }
}

#[test]
fn websocket_stated_limits_bind_the_window_they_count_and_leave_rest_standing() {
    let budgets = Budgets::new(BudgetLimits::usdm()).unwrap();
    let evidence = |limit, count| RateEvidence {
        counters: [("x-mbx-used-weight-1m".to_owned(), count)]
            .into_iter()
            .collect(),
        stated_weight_per_minute: Some(limit),
        ..RateEvidence::default()
    };
    budgets.observe(&evidence(5, 4), 1000, true).unwrap();
    // A later, laxer statement does not loosen the stricter one.
    budgets.observe(&evidence(9, 6), 1000, true).unwrap();
    let usage = budgets.usage(2000).unwrap();
    assert_eq!(
        (
            usage.ws_request_weight.unwrap().limit,
            usage.ws_request_weight.unwrap().used
        ),
        (5, 6)
    );
    // The WebSocket statement leaves the REST window on its documented figure.
    assert_eq!(
        (usage.request_weight.limit, usage.request_weight.used),
        (2400, 0)
    );
    let ws_call = Cost {
        ws_weight: 1,
        ..Cost::default()
    };
    assert_refused(&budgets, ws_call, 2000, 58_000);
}

/// One refusal states `delay`, and the same attempt is admitted after exactly that long, not a
/// millisecond earlier.
fn assert_admitted_after(budgets: &Budgets, cost: Cost, now: u64, delay: u64) {
    assert_refused(budgets, cost, now, delay);
    assert_refused(budgets, cost, now + delay - 1, 1);
    budgets.admit(cost, now + delay).unwrap();
}

fn cooldown(seconds: u64) -> RateEvidence {
    RateEvidence {
        retry_after: Some(Duration::from_secs(seconds)),
        ..RateEvidence::default()
    }
}

fn one_order() -> Cost {
    Cost {
        orders10: 1,
        ..Cost::default()
    }
}

#[test]
fn a_refused_order_waits_for_the_longest_full_order_window() {
    let budgets = Budgets::new(BudgetLimits::usdm().orders(1, 1)).unwrap();
    budgets.admit(one_order(), 1_000).unwrap();
    // Both the 10 s and the 60 s window are full.
    assert_admitted_after(&budgets, one_order(), 2_000, 58_000);
}

#[test]
fn a_refused_order_waits_for_the_longest_stated_order_window() {
    let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
    for window in [1_000, 86_400_000] {
        budgets.observe_order_window(window, 2, 2, 500).unwrap();
    }
    assert_admitted_after(&budgets, one_order(), 600, 86_399_900);
}

#[test]
fn a_refusal_waits_for_the_longest_budget_of_every_kind() {
    let limits = || BudgetLimits::usdm().weight_per_minute(1);
    let request = Cost {
        weight: 1,
        ..Cost::default()
    };
    // Weight of a minute, and raw requests of five minutes.
    let mut raw = limits();
    raw.raw_requests_per_five_minutes = Some(1);
    let budgets = Budgets::new(raw).unwrap();
    let cost = Cost {
        raw_requests: 1,
        ..request
    };
    budgets.admit(cost, 0).unwrap();
    assert_admitted_after(&budgets, cost, 1_000, 299_000);
    // A short cooldown in front of a full window, and a long one.
    for (seconds, delay) in [(2, 59_000), (90, 90_000)] {
        let budgets = Budgets::new(limits()).unwrap();
        budgets.admit(request, 0).unwrap();
        budgets.observe(&cooldown(seconds), 1_000, false).unwrap();
        assert_admitted_after(&budgets, request, 1_000, delay);
    }
    // The IP address and the account are both full, and so is a sliding endpoint window.
    let budgets = Budgets::new(limits().orders(1, 10)).unwrap();
    let cost = Cost {
        rolling: Some(RollingLimit {
            endpoint: "/sliding",
            window_millis: 50_000,
            requests: 1,
        }),
        orders10: 1,
        ..request
    };
    budgets.admit(cost, 30_000).unwrap();
    assert_admitted_after(&budgets, cost, 30_000, 50_000);
    // A monthly quota outlasts a minute. The first month of 1970 has 31 days.
    let budgets = Budgets::new(limits()).unwrap();
    let cost = Cost {
        download: Some(DownloadQuota::Trades),
        ..request
    };
    for minute in 0..5 {
        budgets.admit(cost, minute * 60_000).unwrap();
    }
    let month = 31 * 86_400_000;
    assert_refused(&budgets, cost, 240_000, month - 240_000);
    budgets.admit(cost, month).unwrap();
}

#[test]
fn orders_of_another_transport_wait_for_its_own_budget_too_and_are_charged_to_neither() {
    let budgets = Budgets::new(BudgetLimits::usdm().orders(1, 10)).unwrap();
    let full = |seconds| {
        let mut refusal = Refusal::default();
        refusal.add(Duration::from_secs(seconds));
        refusal
    };
    let refused = |count, refusal, wait| {
        let result = budgets.admit_placements(Cost::placing(count), 1_000, refusal);
        assert!(
            matches!(result, Err(Error::Admission { retry_after })
                if retry_after == Duration::from_secs(wait)),
            "{result:?}"
        );
    };
    // Nothing was charged for the order that only the other budget refused.
    refused(1, full(3), 3);
    budgets
        .admit_placements(Cost::placing(1), 1_000, Refusal::default())
        .unwrap();
    refused(1, full(3), 9);
    refused(1, full(20), 20);
    refused(0, full(3), 3);
}

#[test]
fn an_order_waits_for_the_longest_of_the_order_limit_the_cooldown_and_a_full_window() {
    let stated = |seconds| crate::RateEvidence {
        retry_after: Some(Duration::from_secs(seconds)),
        ..crate::RateEvidence::default()
    };
    // At second 1 the ten-second window of the one order has nine seconds left.
    for (order_limit, cooldown, wait) in [(20, 3, 20), (3, 20, 20), (3, 4, 9)] {
        let budgets = Budgets::new(BudgetLimits::usdm().orders(1, 10)).unwrap();
        let order = Cost::placing(1);
        budgets.admit(order, 1_000).unwrap();
        let orders = RetryScope::AccountOrders;
        budgets
            .observe_scoped(&stated(order_limit), 1_000, false, orders)
            .unwrap();
        budgets.observe(&stated(cooldown), 1_000, false).unwrap();
        assert_refused(&budgets, order, 1_000, wait * 1_000);
        // Anything else of the account waits for the cooldown alone.
        assert_refused(&budgets, Cost::default(), 1_000, cooldown * 1_000);
    }
}

fn connection() -> Cost {
    Cost {
        connections: 1,
        ..Cost::default()
    }
}

/// A Spot owner whose five-minute connection window has room for `room` more attempts.
fn spot_with_connections_left(room: u64, now: u64) -> Budgets {
    let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
    for _ in room..300 {
        budgets.admit(connection(), now).unwrap();
    }
    budgets
}

fn wait_of<T>(result: Result<T, Error>) -> Option<Duration> {
    match result {
        Err(Error::Admission { retry_after }) => Some(retry_after),
        Ok(_) => None,
        Err(error) => panic!("{error:?}"),
    }
}

#[test]
fn an_upgrade_waits_for_its_own_pool_and_for_the_window_of_another_owner() {
    let host = Budgets::new(BudgetLimits::unpublished()).unwrap();
    let window = spot_with_connections_left(0, 0);
    let wait = |now| wait_of(host.admit_handshake(connection(), now, Some(&window)));
    host.observe(&cooldown(2), 1_000, false).unwrap();
    assert_eq!(wait(1_000), Some(Duration::from_secs(299)));
    host.observe(&cooldown(400), 1_000, false).unwrap();
    assert_eq!(wait(1_000), Some(Duration::from_secs(400)));
    assert_eq!(wait(401_000), None);
}

#[test]
fn an_upgrade_that_its_own_pool_refuses_takes_no_place_in_the_window_of_another_owner() {
    let host = Budgets::new(BudgetLimits::unpublished()).unwrap();
    let window = spot_with_connections_left(1, 0);
    let wait = |now| wait_of(host.admit_handshake(connection(), now, Some(&window)));
    host.observe(&cooldown(2), 1_000, false).unwrap();
    for _ in 0..2 {
        assert_eq!(wait(1_000), Some(Duration::from_secs(2)));
    }
    assert_eq!(wait(3_000), None);
    assert_eq!(wait(3_000), Some(Duration::from_secs(297)));
}

#[test]
fn an_attempt_refused_after_its_charge_waits_until_a_new_one_fits_beside_it() {
    let mut one_upgrade = BudgetLimits::spot();
    one_upgrade.weight_per_minute = 2;
    let weight = Cost {
        ws_weight: 2,
        ..connection()
    };
    // The attempt takes the last weight, the last connection of its own pool, or the last
    // connection of another owner. The cooldown that refuses it is shorter than any of them.
    for (budgets, window, cost, seconds) in [
        (Budgets::new(one_upgrade).unwrap(), None, weight, 59),
        (
            spot_with_connections_left(1, 1_000),
            None,
            connection(),
            299,
        ),
        (
            Budgets::new(BudgetLimits::unpublished()).unwrap(),
            Some(spot_with_connections_left(1, 1_000)),
            Cost::default(),
            299,
        ),
    ] {
        let admit = |now| budgets.admit_handshake(cost, now, window.as_ref());
        let charge = admit(1_000).unwrap();
        budgets.validate_handshake_charge(&charge, 1_000).unwrap();
        budgets.observe(&cooldown(2), 1_000, false).unwrap();
        let wait = Duration::from_secs(seconds);
        let refused = budgets.validate_handshake_charge(&charge, 1_000);
        assert_eq!(wait_of(refused), Some(wait));
        let fits = 1_000 + seconds * 1_000;
        assert_eq!(wait_of(admit(fits - 1)), Some(Duration::from_millis(1)));
        assert_eq!(wait_of(admit(fits)), None);
    }
}

#[test]
fn a_charged_attempt_that_no_longer_fits_waits_for_its_longest_window() {
    let mut limits = BudgetLimits::usdm();
    limits.raw_requests_per_five_minutes = Some(10);
    let budgets = Budgets::new(limits).unwrap();
    let cost = Cost {
        weight: 1,
        raw_requests: 1,
        ..Cost::default()
    };
    let charge = budgets.admit_precharged(cost, 1_000, "synthetic").unwrap();
    budgets.observe(&cooldown(2), 1_000, false).unwrap();
    // The caller then reserves everything that is left.
    budgets
        .set_exit_reserve(ExitReserve::default().request_weight(2400).raw_requests(10))
        .unwrap();
    assert!(matches!(
        budgets.validate_handshake_charge(&charge, 1_000),
        Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(299)
    ));
    // The charge lapses with its minute. What stays is a cooldown, if there is one, and then
    // the wait of a new attempt.
    budgets.observe(&cooldown(100), 1_000, false).unwrap();
    let lapsed = budgets.validate_handshake_charge(&charge, 61_000);
    assert_eq!(wait_of(lapsed), Some(Duration::from_secs(239)));
    budgets.set_exit_reserve(ExitReserve::default()).unwrap();
    let lapsed = budgets.validate_handshake_charge(&charge, 61_000);
    assert_eq!(wait_of(lapsed), Some(Duration::from_secs(40)));
    assert!(matches!(
        budgets.validate_handshake_charge(&charge, 101_000),
        Err(Error::NotSent { .. })
    ));
}
