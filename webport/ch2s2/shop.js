const VALID_TEMPLATE = /^(Athena[A-Za-z]+|Token):[A-Za-z0-9._-]+$/;

export function ch2s2ShopCatalog(value) {
  if (!value || !Array.isArray(value.storefronts) || value.storefronts.length > 24) {
    throw new Error("The Chapter 2 Season 2 Item Shop returned an invalid catalog.");
  }
  const seen = new Set();
  const sections = [];
  for (const front of value.storefronts) {
    if (!front || typeof front.name !== "string" || !Array.isArray(front.catalogEntries)) continue;
    if (front.name === "CurrencyStorefront") continue;
    const label = {
      BRWeeklyStorefront: "FEATURED",
      BRDailyStorefront: "DAILY",
      BRSeason12: "SEASON 12 BATTLE PASS",
    }[front.name] || front.name.toUpperCase();
    const offers = [];
    for (const entry of front.catalogEntries) {
      if (!entry || typeof entry.offerId !== "string" || seen.has(entry.offerId)) continue;
      const price = entry.prices?.[0];
      if (!price || price.currencyType !== "MtxCurrency" || !Number.isSafeInteger(price.finalPrice) || price.finalPrice < 0) continue;
      const grant = Array.isArray(entry.itemGrants)
        ? entry.itemGrants.find(item => typeof item?.templateId === "string" && VALID_TEMPLATE.test(item.templateId))
        : null;
      if (!grant) continue;
      seen.add(entry.offerId);
      offers.push({
        id: entry.offerId,
        title: typeof entry.title === "string" && entry.title.trim() ? entry.title.trim() : grant.templateId.split(":")[1],
        price: price.finalPrice,
        template: grant.templateId,
        owned: Boolean(entry.owned),
        isToken: grant.templateId.startsWith("Token:"),
      });
    }
    if (offers.length) sections.push({ id: front.name, name: label, offers });
  }
  return sections;
}

export function cosmeticIconUrl(template) {
  const id = typeof template === "string" && template.includes(":") ? template.split(":")[1] : "";
  return /^[A-Za-z0-9._-]{1,128}$/.test(id) ? `../cosmetics/${encodeURIComponent(id)}.png` : null;
}

export class Ch2s2Shop {
  constructor(getAuth, onBalance) {
    this.getAuth = getAuth;
    this.onBalance = onBalance;
    this.sectionsEl = document.getElementById("shop-sections");
    this.statusEl = document.getElementById("shop-status");
    this.retryBtn = document.getElementById("shop-retry-btn");
    this.busy = false;
    this.retryBtn.addEventListener("click", () => this.load());
  }

  async load() {
    const auth = this.getAuth();
    if (!auth) return;
    this.statusEl.textContent = "Loading Season 12 shop…";
    this.retryBtn.hidden = true;
    try {
      const response = await auth.authorized("/api/v1/game/item-shop?build=12.41");
      if (Number.isSafeInteger(response?.balance) && response.balance >= 0) this.onBalance?.(response.balance);
      const sections = ch2s2ShopCatalog(response);
      this.sectionsEl.replaceChildren(...sections.map(section => this.renderSection(section)));
      this.statusEl.textContent = sections.length ? "" : "No Season 12 offers available yet.";
    } catch (error) {
      this.sectionsEl.replaceChildren();
      this.statusEl.textContent = error.message || "Could not load Item Shop.";
      this.retryBtn.hidden = false;
    }
  }

  renderSection(section) {
    const wrap = document.createElement("section");
    wrap.className = "shop-section";
    const heading = document.createElement("h3");
    heading.textContent = section.name;
    const grid = document.createElement("div");
    grid.className = "shop-tiles";
    for (const offer of section.offers) {
      const card = document.createElement("article");
      card.className = "shop-tile";
      const placeholder = document.createElement("div");
      placeholder.className = "tile-placeholder";
      placeholder.textContent = offer.isToken ? "Battle Pass" : "12.41 Item";
      const iconUrl = cosmeticIconUrl(offer.template);
      if (iconUrl && !offer.isToken) {
        const img = document.createElement("img");
        img.alt = offer.title;
        img.loading = "lazy";
        img.src = iconUrl;
        img.addEventListener("error", () => img.replaceWith(placeholder), { once: true });
        card.append(img);
      } else {
        card.append(placeholder);
      }
      const title = document.createElement("h4");
      title.textContent = offer.title;
      const price = document.createElement("p");
      price.className = "shop-price";
      price.textContent = offer.owned ? "Owned" : `${offer.price.toLocaleString()} V-Bucks`;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "btn-gold";
      btn.textContent = offer.owned ? "Owned" : "Purchase";
      btn.disabled = offer.owned || this.busy;
      btn.addEventListener("click", () => this.purchase(offer, btn, price));
      card.append(title, price, btn);
      grid.append(card);
    }
    wrap.append(heading, grid);
    return wrap;
  }

  async purchase(offer, btn, priceEl) {
    const auth = this.getAuth();
    if (!auth || this.busy || offer.owned) return;
    if (btn.dataset.confirm !== "true") {
      btn.dataset.confirm = "true";
      btn.textContent = `Confirm (${offer.price.toLocaleString()} V)`;
      setTimeout(() => {
        if (!offer.owned && btn.dataset.confirm === "true") {
          delete btn.dataset.confirm;
          btn.textContent = "Purchase";
        }
      }, 4500);
      return;
    }
    this.busy = true;
    delete btn.dataset.confirm;
    btn.disabled = true;
    btn.textContent = "Purchasing…";
    const requestId = `c2s2-${Date.now()}-${Math.random().toString(16).slice(2, 10)}`;
    try {
      const res = await auth.authorized("/api/v1/game/item-shop/purchase", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          build: "12.41",
          offer_id: offer.id,
          expected_price: offer.price,
          request_id: requestId,
        }),
      });
      offer.owned = true;
      btn.textContent = "Owned";
      priceEl.textContent = "Owned";
      if (Number.isSafeInteger(res?.balance) && res.balance >= 0) this.onBalance?.(res.balance);
      this.statusEl.textContent = `Purchased ${offer.title}.`;
    } catch (error) {
      btn.disabled = false;
      btn.textContent = "Purchase";
      this.statusEl.textContent = error.message || "Purchase failed.";
    } finally {
      this.busy = false;
    }
  }
}
