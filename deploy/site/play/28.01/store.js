export const FREE_PACKS = Object.freeze([1000, 2800, 13500]);

function purchaseId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return "wf-" + Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
}

export class PurchaseStore {
  constructor(auth, storage, createId = purchaseId) {
    this.auth = auth;
    this.createId = createId;
    this.busy = false;
    try { this.storage = storage === undefined ? globalThis.sessionStorage : storage; } catch { this.storage = null; }
  }

  async purchase(amount) {
    if (this.busy) throw new Error("A purchase is already being processed.");
    if (!FREE_PACKS.includes(amount) || !this.auth.user) throw new Error("Choose an available Winterfest V-Bucks offer.");
    this.busy = true;
    const user = this.auth.user;
    const key = `retrora.winterfest.purchase.${encodeURIComponent(user)}.${amount}`;
    try {
      let id;
      try {
        id = this.storage.getItem(key);
        if (!/^wf-[a-f0-9]{32}$/.test(id || "")) id = this.createId();
        if (!/^wf-[a-f0-9]{32}$/.test(id || "")) throw new Error("Invalid purchase reference.");
        this.storage.setItem(key, id);
        if (this.storage.getItem(key) !== id) throw new Error("Purchase reference was not saved.");
      } catch {
        throw new Error("Your browser could not save the purchase reference. Enable site storage and try again.");
      }
      const balance = await this.auth.purchase(amount, id);
      if (this.auth.user !== user) throw new Error("Your sign-in changed. Please try again.");
      return { user, amount, purchaseId: id, balance, key };
    } finally { this.busy = false; }
  }

  complete(receipt) {
    if (receipt.user !== this.auth.user) throw new Error("Your sign-in changed. Please try again.");
    try {
      if (this.storage.getItem(receipt.key) === receipt.purchaseId) this.storage.removeItem(receipt.key);
    } catch {}
  }
}

export function receiptDelay(signal) {
  return new Promise((resolve, reject) => {
    if (signal.aborted) { reject(signal.reason || new DOMException("Purchase closed.", "AbortError")); return; }
    const abort = () => {
      clearTimeout(timer);
      reject(signal.reason || new DOMException("Purchase closed.", "AbortError"));
    };
    const timer = setTimeout(() => { signal.removeEventListener("abort", abort); resolve(); }, 3000);
    signal.addEventListener("abort", abort, { once: true });
  });
}
