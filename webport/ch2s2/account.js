import { Auth as BaseAuth, accountHome, apiBase as frontendApiBase, forget, readKey } from "../frontend.js?v=__BUILD__";

export const CH2S2_BUILD = "12.41";
export const CH2S2_PURCHASE_PREFIX = "c2s2-";

export { accountHome, forget, readKey };

export function apiBase(params = new URLSearchParams(globalThis.location?.search || "")) {
  return frontendApiBase(params);
}

export class Auth extends BaseAuth {
  async me(access = readKey("retrora.access")) {
    const token = access || await this.refresh();
    const profile = await this.call("/api/v1/me", { headers: { authorization: "Bearer " + token } });
    if (typeof profile.username !== "string" || !profile.username.trim() || profile.username.length > 64 || /[\u0000-\u001f\u007f]/.test(profile.username)) {
      throw new Error("The account service returned an invalid player profile.");
    }
    this.user = profile.username;
    this.admin = profile.is_admin === true;
    return profile;
  }

  async authorized(path, options = {}) {
    const user = this.user;
    let access = readKey("retrora.access");
    const current = () => this.user === user && readKey("retrora.access") === access;
    if (!user || !access) throw new Error("Sign in to use the Chapter 2 locker and shop.");
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        const result = await this.call(path, { ...options, cache: "no-store", headers: { ...options.headers, authorization: "Bearer " + access } });
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
        return result;
      } catch (error) {
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
        if (error.status !== 401 || attempt !== 0) throw error;
        access = await this.refresh();
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
        await this.me(access);
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
      }
    }
  }
}

export async function fetchCh2s2Shop(auth) {
  return auth.authorized(`/api/v1/game/item-shop?build=${CH2S2_BUILD}`);
}

export async function fetchCh2s2Locker(auth) {
  return auth.authorized(`/api/v1/cosmetics/locker?build=${CH2S2_BUILD}`);
}

export async function saveCh2s2Loadout(auth, slot, template, variants = []) {
  if (!Array.isArray(variants) || variants.length > 16 || variants.some(variant => !variant || typeof variant.channel !== "string"
      || typeof variant.active !== "string" || !/^[A-Za-z0-9_]{1,64}$/.test(variant.channel) || !/^[A-Za-z0-9_]{1,64}$/.test(variant.active))) {
    throw new Error("Choose an available Agent style.");
  }
  const body = { slot, template };
  if (variants.length) body.variants = variants;
  return auth.authorized(`/api/v1/cosmetics/loadout?build=${CH2S2_BUILD}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export async function saveCh2s2Favorite(auth, template, favorite) {
  if (typeof template !== "string" || !/^Athena[A-Za-z]+:[A-Za-z0-9_-]{1,128}$/.test(template) || typeof favorite !== "boolean") {
    throw new Error("Choose a Locker item to favorite.");
  }
  try {
    await auth.authorized(`/api/v1/cosmetics/favorite?build=${CH2S2_BUILD}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ template, favorite }),
    });
    return { supported: true };
  } catch (error) {
    if (error?.status === 404 || error?.status === 405) return { supported: false };
    throw error;
  }
}

export async function purchaseCh2s2Offer(auth, offerId, purchaseId) {
  return auth.authorized("/api/v1/game/item-shop/purchase", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      build: CH2S2_BUILD,
      offer_id: offerId,
      purchase_id: purchaseId,
    }),
  });
}
