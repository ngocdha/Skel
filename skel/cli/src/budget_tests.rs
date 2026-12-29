use codex_protocol::error::ResponseIncompleteError;
use futures::stream;

use super::*;

fn price() -> SkelPrice {
    SkelPrice {
        input: 1.0,
        cached_input: Some(0.1),
        output: 4.0,
    }
}

fn budget(asked: Asked, price: Option<SkelPrice>) -> Arc<Budget> {
    Budget::new(asked, price).unwrap().unwrap()
}

fn usage(input: i64, cached: i64, output: i64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        cached_input_tokens: cached,
        output_tokens: output,
        total_tokens: input + output,
        ..TokenUsage::default()
    }
}

/// One request that is sent and answers with `usage`, as Core does it.
async fn send(budget: &Budget, usage: Option<TokenUsage>) -> bool {
    let events = match usage {
        Some(usage) => vec![Ok(ResponseEvent::Completed {
            response_id: "r".into(),
            engine_timing: None,
            token_usage: Some(usage),
            usage_metadata: None,
            reasoning_removals: None,
            end_turn: None,
        })],
        // The stream broke before the server said what it used.
        None => vec![],
    };
    answer(budget, events).await
}

async fn answer(budget: &Budget, events: Vec<Result<ResponseEvent, ModelResponseError>>) -> bool {
    if budget.budget_exhausted("t").await {
        return false;
    }
    let response = budget.request(ModelRequestInput {
        kind: ModelRequestKind::Generation,
        thread_id: "t",
        client_metadata: &mut None,
        model: "m",
    });
    let seen = response.unwrap().intercept(stream::iter(events).boxed());
    seen.count().await;
    true
}

#[tokio::test]
async fn the_request_after_the_last_allowed_one_is_not_sent() {
    let asked = Asked {
        requests: Some(3),
        ..Asked::default()
    };
    let budget = budget(asked, None);
    // A request that fails counts: a loop of them is what the ceiling is for.
    for answers in [true, false, true] {
        assert!(send(&budget, answers.then(|| usage(10, 0, 1))).await);
        assert_eq!(budget.hit(), None);
    }
    assert!(!send(&budget, None).await);
    assert!(!send(&budget, None).await);
    assert_eq!(budget.hit(), Some(Ceiling::Requests));
    let said = budget.stopped().unwrap();
    assert!(said.contains("3 requests of at most 3"), "{said}");
    assert!(said.contains("--max-requests"), "{said}");
}

#[tokio::test]
async fn tokens_count_input_and_output_and_the_crossing_request_completes() {
    let asked = Asked {
        tokens: Some(1_000),
        ..Asked::default()
    };
    let budget = budget(asked, None);
    assert!(send(&budget, Some(usage(400, 300, 100))).await);
    // 500 of 1,000 so far, and this one takes it over: it was sent before that was known.
    assert!(send(&budget, Some(usage(900, 0, 200))).await);
    assert!(!send(&budget, None).await);
    assert_eq!(budget.hit(), Some(Ceiling::Tokens));
    assert_eq!(budget.used(), json!({"requests": 2, "tokens": 1_600}));
    assert!(
        budget
            .stopped()
            .unwrap()
            .contains("1600 tokens of at most 1000")
    );
}

#[tokio::test]
async fn an_answer_that_was_cut_off_counts_as_what_the_server_says_it_used() {
    let asked = Asked {
        tokens: Some(1_000),
        ..Asked::default()
    };
    let budget = budget(asked, None);
    let cut = |token_usage| {
        vec![Err(ModelResponseError::ResponseIncomplete(Box::new(
            ResponseIncompleteError {
                partial_output: vec![],
                reason: "max_output_tokens".into(),
                response_id: None,
                token_usage,
            },
        )))]
    };
    // One that names no usage has nothing to count.
    assert!(answer(&budget, cut(None)).await);
    assert!(answer(&budget, cut(Some(usage(900, 0, 100)))).await);
    assert_eq!(budget.used(), json!({"requests": 2, "tokens": 1_000}));
    assert!(!send(&budget, None).await);
    assert_eq!(budget.hit(), Some(Ceiling::Tokens));
}

#[tokio::test]
async fn money_is_counted_with_the_profiles_price() {
    let asked = Asked {
        spend: Some(0.01),
        ..Asked::default()
    };
    let budget = budget(asked, Some(price()));
    // 2,000 fresh at $1, 8,000 cached at $0.10 and 1,000 out at $4 a million: $0.0068.
    assert!(send(&budget, Some(usage(10_000, 8_000, 1_000))).await);
    assert_eq!(budget.used()["spend_usd"], json!(0.0068));
    assert_eq!(budget.hit(), None);
    assert!(send(&budget, Some(usage(10_000, 8_000, 1_000))).await);
    assert!(!send(&budget, None).await);
    assert_eq!(budget.hit(), Some(Ceiling::Spend));
    let said = budget.stopped().unwrap();
    assert!(said.contains("$0.01 of at most $0.01"), "{said}");
    assert_eq!(budget.limits(), Some(json!({"spend_usd": 0.01})));
}

#[tokio::test]
async fn what_earlier_runs_used_counts_for_tokens_and_money_but_not_requests() {
    let asked = Asked {
        requests: Some(1),
        tokens: Some(1_000),
        spend: None,
    };
    let budget = budget(asked, Some(price()));
    budget.began_with(&usage(900, 0, 50));
    assert!(send(&budget, Some(usage(100, 0, 10))).await);
    assert!(!send(&budget, None).await);
    // Both are reached, and the one asked first is the reason given.
    assert_eq!(budget.hit(), Some(Ceiling::Requests));
    assert_eq!(budget.used()["tokens"], json!(1_060));

    let resumed = super::Budget::new(
        Asked {
            tokens: Some(1_000),
            ..Asked::default()
        },
        None,
    )
    .unwrap()
    .unwrap();
    resumed.began_with(&usage(900, 0, 100));
    assert!(
        !send(&resumed, None).await,
        "nothing is sent for a session that is over it"
    );
    assert_eq!(resumed.used()["requests"], json!(0));
}

#[test]
fn a_ceiling_on_spending_is_refused_without_a_price() {
    let spend = Asked {
        spend: Some(1.0),
        ..Asked::default()
    };
    let err = Budget::new(spend, None).unwrap_err().to_string();
    assert!(
        err.contains("[skel.price]") && err.contains("--max-tokens"),
        "{err}"
    );
    assert!(Budget::new(spend, Some(price())).unwrap().is_some());
    // Nothing to count is no budget at all, and a price alone is one: what was spent is told.
    assert!(Budget::new(Asked::default(), None).unwrap().is_none());
    let told = Budget::new(Asked::default(), Some(price()))
        .unwrap()
        .unwrap();
    assert_eq!(told.limits(), None);
    assert_eq!(told.told(), None);
}

#[test]
fn amounts_that_are_no_money_are_refused() {
    for spend in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e12] {
        let asked = Asked {
            spend: Some(spend),
            ..Asked::default()
        };
        assert!(Budget::new(asked, Some(price())).is_err(), "{spend}");
    }
    for (requests, tokens) in [(Some(0), None), (None, Some(0))] {
        let asked = Asked {
            requests,
            tokens,
            spend: None,
        };
        assert!(Budget::new(asked, None).is_err());
    }
    let wrong = SkelPrice {
        input: -0.1,
        ..price()
    };
    let err = Budget::new(Asked::default(), Some(wrong)).unwrap_err();
    assert!(format!("{err:#}").contains("[skel.price] input"), "{err:#}");
}

#[test]
fn cached_input_costs_as_input_where_the_profile_gives_no_price_for_it() {
    let plain = Price::of(SkelPrice {
        cached_input: None,
        ..price()
    })
    .unwrap();
    let used = Used {
        requests: 1,
        input: 1_000_000,
        cached: 900_000,
        output: 0,
    };
    assert_eq!(plain.cost(&used), 1_000_000);
    assert_eq!(Price::of(price()).unwrap().cost(&used), 190_000);
    // A part of a millionth is rounded up, and more cached input than input is not believed.
    let odd = Used {
        input: 1,
        cached: 5,
        ..Used::default()
    };
    assert_eq!(Price::of(price()).unwrap().cost(&odd), 1);
}

#[test]
fn money_is_written_as_people_write_it() {
    for (micros, said) in [
        (0, "$0.00"),
        (31, "$0.0001"),
        (3_100, "$0.0031"),
        (10_000, "$0.01"),
        (2_500_000, "$2.50"),
        (12_345_678, "$12.34"),
    ] {
        assert_eq!(dollars(micros), said);
    }
}

#[test]
fn the_flags_take_the_place_of_the_profiles_ceilings_one_by_one() {
    let flags = Asked {
        tokens: Some(5),
        ..Asked::default()
    };
    let profile = Asked {
        requests: Some(9),
        tokens: Some(7),
        spend: Some(1.0),
    };
    let both = flags.or(profile);
    assert_eq!(
        both,
        Asked {
            requests: Some(9),
            tokens: Some(5),
            spend: Some(1.0)
        }
    );
    let told = budget(both, Some(price())).told().unwrap();
    assert_eq!(told, "stops at 9 requests, 5 tokens, $1.00");
}
