import type { CatalogProductCard } from '../types';

export function ProductCard({ product }: { product: CatalogProductCard }) {
  return (
    <article>
      <h3>{product.title}</h3>
      <p>{product.summary}</p>
    </article>
  );
}
