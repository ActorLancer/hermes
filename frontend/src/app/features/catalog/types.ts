export type CatalogFacetBucket = {
  key: string;
  label: string;
  count: number;
};

export type CatalogFacets = {
  categories: CatalogFacetBucket[];
  tags: CatalogFacetBucket[];
  sellers: CatalogFacetBucket[];
  delivery_modes: CatalogFacetBucket[];
  price_ranges: CatalogFacetBucket[];
  quality_ranges: CatalogFacetBucket[];
  chain_verified: CatalogFacetBucket[];
};

export type CatalogProductCard = {
  id: string;
  slug: string;
  title: string;
  summary: string;
  description?: string | null;
  cover_image_url?: string | null;
  seller: {
    slug: string;
    display_name: string;
  };
  quality: {
    score?: number | null;
    grade?: string | null;
  };
  chain: {
    verified: boolean;
  };
  delivery_modes: string[];
  price: {
    min_price_cents?: number | null;
    max_price_cents?: number | null;
    currency: string;
  };
  badges: string[];
};

export type CatalogProductDetail = CatalogProductCard & {
  seller_profile?: {
    public_slug: string;
    display_name: string;
    bio?: string | null;
  } | null;
  quality_summary?: Record<string, unknown>;
  chain_proof_summary?: Record<string, unknown>;
  preview: {
    sample_available: boolean;
    preview_available: boolean;
    fields: Array<{
      table_name?: string | null;
      name: string;
      type: string;
      description?: string | null;
    }>;
  };
  sales_plans: Array<{
    id: string;
    name: string;
    delivery_mode: string;
    price_cents: number;
    currency: string;
  }>;
};

export type CatalogSearchResponse = {
  items: CatalogProductCard[];
  facets: CatalogFacets;
  total: number;
  page: number;
  page_size: number;
};

export type CatalogPurchaseIntentResponse = {
  can_purchase: boolean;
  product_id: string;
  listing_id: string;
  sales_plan_id: string;
  quantity: number;
  subtotal_amount: string;
  price_snapshot: {
    price_cents: number;
    price_amount: string;
    currency: string;
  };
  next: {
    create_order_endpoint: string;
  };
};
