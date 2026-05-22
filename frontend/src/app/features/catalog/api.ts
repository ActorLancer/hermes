import type {
  CatalogFacets,
  CatalogProductDetail,
  CatalogSearchResponse,
  CatalogPurchaseIntentResponse,
} from './types';

const API_BASE = '/api/v1';

function toQueryString(params: Record<string, string | number | boolean | string[] | undefined>) {
  const searchParams = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value === undefined) continue;
    if (Array.isArray(value)) {
      for (const item of value) searchParams.append(key, item);
      continue;
    }
    searchParams.set(key, String(value));
  }
  return searchParams.toString();
}

export async function getCatalogProducts(params: Record<string, string | number | boolean | string[] | undefined> = {}) {
  const qs = toQueryString(params);
  const res = await fetch(`${API_BASE}/public/catalog/products${qs ? `?${qs}` : ''}`, {
    credentials: 'include',
  });
  return res.json() as Promise<CatalogSearchResponse>;
}

export async function getCatalogProduct(slug: string) {
  const res = await fetch(`${API_BASE}/public/catalog/products/${slug}`, {
    credentials: 'include',
  });
  return res.json() as Promise<CatalogProductDetail>;
}

export async function getCatalogFacets(params: Record<string, string | number | boolean | string[] | undefined> = {}) {
  const qs = toQueryString(params);
  const res = await fetch(`${API_BASE}/public/catalog/facets${qs ? `?${qs}` : ''}`, {
    credentials: 'include',
  });
  return res.json() as Promise<CatalogFacets>;
}

export async function getPurchaseIntent(slug: string, salesPlanId: string) {
  const res = await fetch(`${API_BASE}/catalog/products/${slug}/purchase-intents`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ sales_plan_id: salesPlanId }),
    credentials: 'include',
  });
  return res.json() as Promise<CatalogPurchaseIntentResponse>;
}
