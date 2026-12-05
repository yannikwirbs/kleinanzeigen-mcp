// Helpers injected into kleinanzeigen.de pages. All functions are idempotent and only read the DOM
// or click the controls a user would click. Nothing here submits a form on its own.
(() => {
  if (window.__kamcp) return true;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  // Decodes Astro action answers (devalue format: flat array, values are indices).
  const devalue = (flat) => {
    if (!Array.isArray(flat)) return null;
    const memo = new Map();
    const hydrate = (i) => {
      if (typeof i !== "number" || i < 0) return null;
      if (memo.has(i)) return memo.get(i);
      const v = flat[i];
      if (Array.isArray(v)) {
        if (typeof v[0] === "string") return null; // special types (Date, Map, …) – not needed
        const out = [];
        memo.set(i, out);
        v.forEach((x) => out.push(hydrate(x)));
        return out;
      }
      if (v && typeof v === "object") {
        const o = {};
        memo.set(i, o);
        for (const k in v) o[k] = hydrate(v[k]);
        return o;
      }
      return v;
    };
    return hydrate(0);
  };
  const norm = (s) => (s || "").toLowerCase().replace(/\s+/g, " ").trim();
  const firstLine = (el) => (el?.innerText || "").split("\n")[0].trim();
  const visible = (el) => !!el && !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
  const matches = (have, want) => {
    const h = norm(have), w = norm(want);
    return h === w || h.startsWith(w) || (w.length > 3 && h.includes(w));
  };
  const best = (items, want, text) =>
    items.find((i) => norm(text(i)) === norm(want)) ||
    items.find((i) => norm(text(i)).startsWith(norm(want))) ||
    items.find((i) => norm(want).length > 3 && norm(text(i)).includes(norm(want)));
  const escape = (el) => el?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  const labelFor = (id) => document.querySelector(`label[for="${CSS.escape(id)}"]`);

  async function waitFor(fn, timeout = 8000, step = 200) {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      const v = fn();
      if (v) return v;
      await sleep(step);
    }
    return null;
  }

  const K = {
    loggedInUser() {
      try {
        const d = JSON.parse(document.getElementById("astroSharedData")?.textContent || "{}");
        if (d.user) return { name: d.user.contactName || null, userId: d.user.userId || null };
      } catch {}
      if (/angemeldet als/i.test(document.body?.innerText || "")) return { name: null, userId: null };
      return null;
    },

    csrfToken() {
      const meta = document.querySelector('meta[name="_csrf"]')?.content;
      if (meta) return meta;
      const input = document.querySelector('input[name="_csrf"]')?.value;
      if (input) return input;
      for (const el of document.querySelectorAll("[data-initialprops]")) {
        try {
          const t = JSON.parse(el.getAttribute("data-initialprops"))?.webContext?.csrfToken;
          if (t) return t;
        } catch {}
      }
      return null;
    },

    categoryId() {
      return document.querySelector('input[name="categoryId"]')?.value || "";
    },

    suggestions() {
      return [...document.querySelectorAll('input[name="category-suggestions"]')].map((r) => ({
        id: r.value,
        label: (r.labels?.[0]?.innerText || "").trim(),
        checked: r.checked,
      }));
    },

    async waitForSuggestions(timeout = 8000) {
      return !!(await waitFor(() => K.suggestions().length > 0 || K.categoryId(), timeout));
    },

    pickSuggestion(want) {
      const list = K.suggestions();
      if (!list.length) return null;
      let hit = null;
      if (!want || !want.length) hit = list[0];
      else
        hit = list.find((s) => {
          const segs = s.label.split("→").map((t) => t.trim());
          return want.every((w, i) => segs[i] && matches(segs[i], w));
        });
      if (!hit) return null;
      const input = document.getElementById("ad-category-picker-" + hit.id);
      (input?.labels?.[0] || input)?.click();
      return hit;
    },

    async pickViaDialog(want) {
      const link = [...document.querySelectorAll("a,button")].find((b) =>
        /Kategorie (ändern|wählen)|Andere Kategorie|Wähle (deine|Ihre) Kategorie/.test(b.innerText || ""),
      );
      if (!link) return { ok: false, error: "Link zur Kategorieauswahl nicht gefunden" };
      link.click();
      const dlg = () => [...document.querySelectorAll("dialog[open]")].find((d) => /Kategorie wählen/.test(d.innerText));
      if (!(await waitFor(dlg, 5000))) return { ok: false, error: "Kategorie-Dialog hat sich nicht geöffnet" };
      const options = () =>
        [...dlg().querySelectorAll("li button")]
          .filter(visible)
          // Breadcrumb entries ("Alle Kategorien / Haus & Garten /") are list buttons too.
          .filter((b) => !/\n\s*\/\s*$/.test(b.innerText) && firstLine(b) !== "Alle Kategorien")
          .map((b) => ({ b, t: firstLine(b), sub: /öffnet Unterkategor/.test(b.innerText) }));
      const cancel = () => [...dlg().querySelectorAll("button")].find((b) => b.innerText.trim() === "Abbrechen")?.click();
      const path = [];
      for (const w of want) {
        const hit = best(options(), w, (o) => o.t);
        if (!hit) {
          const available = options().map((o) => o.t);
          cancel();
          return { ok: false, error: `Kategorie "${w}" nicht gefunden`, path, available };
        }
        hit.b.click();
        path.push(hit.t);
        await sleep(700);
      }
      // Go deeper while the current level still offers sub categories and nothing concrete was chosen.
      for (let i = 0; i < 3; i++) {
        const apply = [...dlg().querySelectorAll("button")].find((b) => b.innerText.trim() === "Übernehmen");
        const opts = options();
        if (apply && !apply.disabled && apply.getAttribute("aria-disabled") !== "true") break;
        if (!opts.length) break;
        const fallback = opts.find((o) => /^(weitere|sonstige|andere)/i.test(o.t));
        if (!fallback) {
          cancel();
          return { ok: false, error: "Kategorie ist nicht eindeutig, bitte genauer angeben", path, available: opts.map((o) => o.t) };
        }
        fallback.b.click();
        path.push(fallback.t);
        await sleep(700);
      }
      const apply = [...dlg().querySelectorAll("button")].find((b) => b.innerText.trim() === "Übernehmen");
      if (!apply) return { ok: false, error: "Button 'Übernehmen' nicht gefunden", path };
      apply.click();
      await waitFor(() => !dlg(), 4000);
      return { ok: !!K.categoryId(), path, categoryId: K.categoryId() };
    },

    attributeFields() {
      return [...document.querySelectorAll('button[role="combobox"]')]
        .filter((b) => b.id && b.id.includes(".") && visible(b))
        .map((b) => {
          const lab = labelFor(b.id)?.innerText || "";
          return {
            key: b.id,
            label: lab.replace(/\*|Erforderlich/g, "").replace(/\s+/g, " ").trim(),
            required: /\*|Erforderlich/.test(lab),
            value: document.querySelector(`input[name="attributeMap[${b.id}]"]`)?.value || "",
            display: firstLine(b),
          };
        });
    },

    async comboOptions(id) {
      const b = document.getElementById(id);
      if (!b) return null;
      b.click();
      await waitFor(() => document.querySelectorAll('[role="option"]').length, 3000);
      const opts = [...document.querySelectorAll('[role="option"]')].map((o) => o.innerText.trim());
      escape(b);
      if (b.getAttribute("aria-expanded") === "true") b.click();
      return opts;
    },

    async selectCombo(id, want) {
      const b = document.getElementById(id);
      if (!b) return { ok: false, error: `Feld ${id} nicht gefunden` };
      b.click();
      await waitFor(() => document.querySelectorAll('[role="option"]').length, 3000);
      const opts = [...document.querySelectorAll('[role="option"]')];
      const hit = best(opts, want, (o) => o.innerText.trim());
      if (!hit) {
        const available = opts.map((o) => o.innerText.trim());
        escape(b);
        if (b.getAttribute("aria-expanded") === "true") b.click();
        return { ok: false, error: `Option "${want}" nicht gefunden`, available };
      }
      const text = hit.innerText.trim();
      hit.click();
      await sleep(400);
      return { ok: true, selected: text };
    },

    conditionButton() {
      return [...document.querySelectorAll('button[aria-haspopup="dialog"]')].find((b) => /Zustand/.test(b.innerText));
    },

    async setCondition(value) {
      const btn = K.conditionButton();
      if (!btn) return { ok: false, error: "Kein Zustand-Feld in dieser Kategorie" };
      btn.click();
      const dlg = await waitFor(() => [...document.querySelectorAll('dialog[open], [role="dialog"]')].find((d) => /Zustand/.test(d.innerText) && d.querySelector('input[type="radio"]')), 4000);
      if (!dlg) return { ok: false, error: "Zustand-Dialog hat sich nicht geöffnet" };
      const radio = [...dlg.querySelectorAll('input[type="radio"]')].find((r) => r.value === value);
      if (!radio) return { ok: false, error: `Zustand "${value}" nicht verfügbar` };
      (radio.labels?.[0] || radio).click();
      await sleep(300);
      const ok = [...dlg.querySelectorAll("button")].find((b) => b.innerText.trim() === "Bestätigen");
      ok?.click();
      await sleep(500);
      const shown = firstLine(K.conditionButton()?.querySelector("div") || K.conditionButton());
      return { ok: true, selected: shown || value };
    },

    clickRadio(id) {
      const r = document.getElementById(id);
      if (!r) return false;
      if (!r.checked) (r.labels?.[0] || r).click();
      return true;
    },

    uncheckPaidFeatures() {
      let n = 0;
      for (const c of document.querySelectorAll('input[type="checkbox"][name="articles"]')) {
        if (c.checked) {
          (c.labels?.[0] || c).click();
          n++;
        }
      }
      return n;
    },

    imageCount() {
      // Uploaded photos are shown as thumbnails with this alt text.
      const thumbs = document.querySelectorAll('img[alt="Bild zur Anzeige"]').length;
      if (thumbs) return thumbs;
      const input = document.querySelector('input[type="file"]');
      let root = input;
      for (let i = 0; i < 6 && root?.parentElement; i++) root = root.parentElement;
      return [...(root || document).querySelectorAll("img")].filter(
        (i) => /^blob:|img\.kleinanzeigen\.de|prod-ads/.test(i.currentSrc || i.src),
      ).length;
    },

    uploaderReady() {
      const input = document.querySelector('input[type="file"]');
      // Astro removes the "ssr" attribute once the island is hydrated and its handlers are attached.
      return !!input && !input.closest("astro-island[ssr]");
    },

    // Fallback: hand a file to the uploader the same way a drop/selection would.
    addFileFromBase64(name, mime, b64) {
      const input = document.querySelector('input[type="file"]');
      if (!input) return false;
      const bin = atob(b64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      const dt = new DataTransfer();
      dt.items.add(new File([bytes], name, { type: mime }));
      input.files = dt.files;
      input.dispatchEvent(new Event("change", { bubbles: true }));
      return true;
    },

    uploadInfo() {
      const input = document.querySelector('input[type="file"]');
      const label = [...document.querySelectorAll("label, div, span")].find(
        (e) => e.children.length === 0 && /^Bilder/.test(e.textContent.trim()),
      );
      let area = label;
      for (let i = 0; i < 4 && area?.parentElement; i++) area = area.parentElement;
      return {
        inputFound: !!input,
        filesOnInput: input?.files?.length ?? null,
        fileNames: input?.files ? [...input.files].map((f) => `${f.name} (${Math.round(f.size / 1024)} KB)`) : [],
        thumbnails: K.imageCount(),
        areaText: (area?.innerText || "").replace(/\s+/g, " ").trim().slice(0, 300),
      };
    },

    locationId() {
      return document.querySelector('input[name="locationId"]')?.value || "";
    },

    errors() {
      const texts = [...document.querySelectorAll('[role="alert"], [id$="-error"], [id*="error-message"]')]
        .filter(visible)
        .map((e) => e.innerText.trim())
        .filter(Boolean);
      return [...new Set(texts)];
    },

    // Kleinanzeigen's own price comparison ("Preisvergleich aktiver Angebote") for the current
    // title, category and attributes. The answer comes in Astro's devalue format.
    async priceRecommendation() {
      const categoryId = Number(K.categoryId());
      const title = document.getElementById("ad-title")?.value || "";
      if (!categoryId || !title) return { ok: false, error: "Titel oder Kategorie fehlt" };
      const attributes = {};
      for (const i of document.querySelectorAll('input[type="hidden"][name^="attributeMap["]')) {
        if (i.value) attributes[i.name.slice(13, -1)] = i.value;
      }
      const r = await fetch("/_actions/postListingWeb.suggestions.getPriceRecommendations/", {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json", accept: "application/json" },
        body: JSON.stringify({ title, categoryId, attributes, posterType: "PRIVATE" }),
      });
      if (!r.ok) return { ok: false, error: `HTTP ${r.status}` };
      const flat = await r.json();
      const d = devalue(flat);
      if (!d || d.recommendedPrice == null) return { ok: false, error: "keine Preisempfehlung" };
      const range = (d.priceRange || []).map((x) => x.price);
      return {
        ok: true,
        recommended: d.recommendedPrice,
        typicalMin: d.minTypicalRange,
        typicalMax: d.maxTypicalRange,
        lowest: range.length ? Math.min(...range) : null,
        highest: range.length ? Math.max(...range) : null,
        comparableAds: (d.ads || []).length,
      };
    },

    // Edit form: removes all current photos (before uploading replacements).
    async removeAllImages() {
      const before = K.imageCount();
      for (let i = 0; i < 25; i++) {
        const b = [...document.querySelectorAll("button")].find(
          (x) => /Bild entfernen/i.test(x.getAttribute("aria-label") || x.innerText || ""),
        );
        if (!b) break;
        b.click();
        await sleep(300);
      }
      return { before, left: K.imageCount() };
    },

    // Category names from the root down to `id`, e.g. ["Haus & Garten", "Wohnzimmer"].
    async categoryPath(id) {
      const r = await fetch("/_actions/postListingWeb.categoryTree.getTree/", {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json", accept: "application/json" },
        body: "{}",
      });
      if (!r.ok) return null;
      const roots = devalue(await r.json()) || [];
      const find = (nodes, path) => {
        for (const n of nodes || []) {
          const p = [...path, n.name];
          if (String(n.id) === String(id)) return p;
          const hit = find(n.children, p);
          if (hit) return hit;
        }
        return null;
      };
      return find(roots, []);
    },

    // Everything needed to re-create an ad, read from its edit form.
    exportForm() {
      const checkedVal = (name) => document.querySelector(`input[name="${name}"]:checked`)?.value ?? null;
      const ship = document.getElementById("ad-shipping-enabled-yes")?.checked
        ? true
        : document.getElementById("ad-shipping-enabled-no")?.checked
          ? false
          : null;
      const cond = K.conditionButton();
      const condText = cond ? firstLine(cond.querySelector("div") || cond) : null;
      return {
        title: document.getElementById("ad-title")?.value || "",
        description: document.getElementById("ad-description")?.value || "",
        price: document.getElementById("ad-price-amount")?.value || "",
        priceType: document.querySelector('input[name="priceType"]')?.value || null,
        categoryId: K.categoryId(),
        attributes: K.attributeFields()
          .filter((f) => f.value && !/condition/.test(f.key))
          .map((f) => ({ label: f.label, value: f.display })),
        condition: condText && !/auswählen|bitte wählen/i.test(condText) ? condText : null,
        shipping: ship,
        buyNow: checkedVal("buyNow"),
        images: [...document.querySelectorAll('input[type="hidden"][name^="adImages"][name$=".url"]')]
          .map((i) => i.value.split("?")[0])
          .filter(Boolean),
      };
    },

    // Upsell dialog after saving ("Hochschieben für 2,99 €" / "Ohne Hochschieben weiter"):
    // clicks only the free "without …" button and returns its text.
    declineUpsell() {
      for (const d of document.querySelectorAll("dialog[open], [role=dialog], [aria-modal=true]")) {
        const b = [...d.querySelectorAll("button, a")].find(
          (x) => /^\s*Ohne\b.*\bweiter\s*$/i.test(x.innerText || "") && !/€/.test(x.innerText || ""),
        );
        if (b) {
          const t = b.innerText.trim();
          b.click();
          return t;
        }
      }
      return null;
    },

    formState() {
      const priceTypeInput = document.querySelector('input[name="priceType"]');
      const checked = (name) => document.querySelector(`input[name="${name}"]:checked`)?.value ?? null;
      const shipping = document.getElementById("ad-shipping-enabled-yes")?.checked
        ? true
        : document.getElementById("ad-shipping-enabled-no")?.checked
          ? false
          : null;
      return {
        url: location.href,
        title: document.getElementById("ad-title")?.value || "",
        descriptionLength: (document.getElementById("ad-description")?.value || "").length,
        categoryId: K.categoryId(),
        categorySuggestion: K.suggestions().find((s) => s.checked)?.label || null,
        attributes: K.attributeFields(),
        condition: K.conditionButton() ? firstLine(K.conditionButton().querySelector("div") || K.conditionButton()) : null,
        price: document.getElementById("ad-price-amount")?.value || "",
        priceType: priceTypeInput?.value || null,
        shipping,
        shippingOptions: [...document.querySelectorAll('input[name^="shippingOptions"]')].map((i) => i.value),
        buyNow: checked("buyNow"),
        zipCode: document.getElementById("ad-zip-code")?.value || "",
        city: document.getElementById("ad-city")?.value || firstLine(document.getElementById("ad-city")) || "",
        contactName: document.getElementById("ad-name")?.value || "",
        images: K.imageCount(),
        paidFeaturesSelected: [...document.querySelectorAll('input[type="checkbox"][name="articles"]:checked')].length,
        errors: K.errors(),
      };
    },

    submitButton(texts) {
      return [...document.querySelectorAll("button")].find((b) => texts.includes(b.innerText.trim()) && visible(b));
    },
  };
  window.__kamcp = K;
  return true;
})();
