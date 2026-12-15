"use strict";

// JS data-layer port of expo/exact3 apps/shop/helpers.contract at 6af62003e.
// A 24-card GraphQL response arrives, the next page is appended and the UI
// receives keyed two-column rows. Generate the network fixtures before timing.
const pages = [];
for (let page = 0; page < 8; page++) {
  const nodes = [];
  for (let i = 0; i < 24; i++) {
    const id = page * 24 + i;
    const handle = "twill-jacket-" + id;
    const amount = (1000 + 37 * id) / 100;
    nodes.push({
      id: "product-" + id, handle, title: "Twill Jacket " + id,
      featuredImage: i % 7 === 0 ? null : {url: "/images/" + handle + (i % 2 ? ".jpg?v=2" : ".jpg")},
      priceRange: {minVariantPrice: {amount: amount.toFixed(2), currencyCode: "USD"}},
      compareAtPriceRange: {minVariantPrice: {amount: (i % 3 ? 0 : amount + 5).toFixed(2), currencyCode: "USD"}},
    });
  }
  pages.push(JSON.stringify({data: {collection: {products: {nodes, pageInfo: {hasNextPage: page !== 7}}}}}));
}

function card(product, index) {
  const url = product.featuredImage?.url ?? "";
  const price = Number(product.priceRange.minVariantPrice.amount);
  const compare = Number(product.compareAtPriceRange.minVariantPrice.amount);
  return {
    id: product.id, handle: product.handle, title: product.title, index,
    image: url && url + (url.includes("?") ? "&" : "?") + "width=480",
    price: "$" + price.toFixed(2), compare: compare > price ? "$" + compare.toFixed(2) : "",
  };
}

function benchMain() {
  let digest = 0;
  let loaded = [];
  for (const page of pages) {
    const products = JSON.parse(page).data.collection.products;
    loaded = loaded.concat(products.nodes);
    const cards = loaded.map(card);
    const rows = [];
    for (let i = 0; i < cards.length; i += 2) {
      rows.push({key: "row-" + (i / 2), cards: cards.slice(i, i + 2)});
    }
    for (const row of rows) {
      digest += row.key.length;
      for (const item of row.cards) {
        digest = (Math.imul(digest, 31) + item.index + item.title.length + item.image.length
          + item.price.charCodeAt(item.price.length - 1) + item.compare.length) | 0;
      }
    }
    if (!products.pageInfo.hasNextPage) break;
  }
  return digest;
}
