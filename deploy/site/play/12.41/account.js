import { Auth, accountHome, apiBase, forget, readKey } from "../frontend.js?v=85d261962d3f";

export const CH2S2_BUILD = "12.41";
export const CH2S2_PURCHASE_PREFIX = "c2s2-";

export { Auth, accountHome, apiBase, forget, readKey };

export async function fetchCh2s2Shop(auth) {
  return auth.authorized(`/api/v1/game/item-shop?build=${CH2S2_BUILD}`);
}

export async function fetchCh2s2Locker(auth) {
  return auth.authorized(`/api/v1/cosmetics/locker?build=${CH2S2_BUILD}`);
}

export async function saveCh2s2Loadout(auth, slot, template) {
  return auth.authorized(`/api/v1/cosmetics/loadout?build=${CH2S2_BUILD}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ slot, template }),
  });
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
