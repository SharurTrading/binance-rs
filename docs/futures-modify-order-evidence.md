<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Futures modification parameter evidence

The shared Futures transport preserves each product's native request models and
validation. This record resolves the `modifyOrder` finding in
[issue #150](https://github.com/SharurTrading/binance-rs/issues/150).

The `checked` and `sha256` fields at the top of each schema file name the catalog copy it
holds. The texts quoted here were read again in the catalogs of 2027-01-02.

| Product and transport | Pinned evidence | Client contract |
| --- | --- | --- |
| USDⓈ-M REST | `schema/usdm-rest.json` requires `quantity` and `price` | Both remain required |
| USDⓈ-M WebSocket API | `schema/usdm-ws.json` requires `quantity` and `price` | Both remain required |
| COIN-M REST | `schema/coinm-rest.json` leaves both optional in its schema; the official endpoint text states “Either quantity or price must be sent. (After CM migration, both quantity and price are required.)” | The existing client requires both, matching the migrated contract |
| Portfolio Margin REST, UM and CM | The catalog requires `quantity` and `price`, and says “Both quantity and price must be sent”. `schema/portfolio-margin-rest.json` leaves `price` out of `required` on purpose | `quantity`, and either `price` or `priceMatch`, [as below](#portfolio-margin) |
| COIN-M WebSocket API | `schema/coinm-ws.json` requires both; official text states “Both quantity and price must be sent.” | Both remain required |

The USDⓈ-M and COIN-M pages also describe `priceMatch` and forbid combining it with `price`.
That text conflicts with the mandatory-price contract. It does not establish that
`priceMatch` replaces mandatory `price` on a modification. The client keeps the
required price and the conflict check; it does not infer an undocumented alternate
request shape. Removing the dead alternate-price guard does not relax admission.
The change log has the same conflict, for REST only. Its
[2024-01-08 entry](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/change-log#2024-01-08)
added `priceMatch` to `PUT /fapi/v1/order` and `PUT /fapi/v1/batchOrders`. Its
[2025-10-21 entry](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/change-log#2025-10-21)
counts these two, `PUT /dapi/v1/order` and `PUT /dapi/v1/batchOrders` among the “place/amend”
flows of `priceMatch`. No entry names `priceMatch` for the WebSocket API request `order.modify`.
COIN-M REST quantity-only or price-only pre-migration requests remain outside this
client's existing migrated modification contract.

## Portfolio Margin

The sources of `PUT /papi/v1/um/order` and `PUT /papi/v1/cm/order` contradict each other:

| Source | What it says |
| --- | --- |
| Catalog, [UM](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#modify-um-order) and [CM](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#modify-cm-order) | `price` is required, and “Both quantity and price must be sent” |
| The same pages | `priceMatch` is a parameter, and cannot be sent together with `price` |
| [Change log, 2024-09-06](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2024-09-06) | `priceMatch` was added to `PUT /papi/v1/um/order` for “order modification” |
| [Change log, 2025-10-21](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2025-10-21) | Both are among the “place/amend flows” of `priceMatch`. Only `OPPONENT_10` and `OPPONENT_20` were withdrawn |

Were a price always required, `priceMatch` could never be used. So the client sends an
amendment with `priceMatch` and no `price`, and the venue decides. It refuses one with both, and
one with neither. This was never tried against the venue, so Binance may refuse such an amendment.

## Tests

`tests/futures_modify_order_contract.rs` covers omitted quantity, omitted price,
`priceMatch` without price, the valid explicit quantity/price form, and the
price/priceMatch conflict for both products and transports. Batch modifications
use this same mandatory-price contract. USDⓈ-M batch members previously accepted
quantity plus `priceMatch` without explicit price; the new regression reproduced
that acceptance before the handwritten guard was corrected.
`tests/advanced_trading_contract.rs` covers the Portfolio Margin amendments.

Sources: official [USDⓈ-M REST modification](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#modify-order),
[USDⓈ-M WebSocket API modification](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-api/trade#modify-order),
[COIN-M REST modification](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#modify-order),
and [COIN-M WebSocket API modification](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-api/trade#modify-order).
