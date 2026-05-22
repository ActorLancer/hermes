import type { CatalogProductCard } from '../types';
import { ProductCard } from './ProductCard';

export function ProductGrid({ items }: { items: CatalogProductCard[] }) {
  return (
    <div>
      {items.map((item) => (
        <ProductCard key={item.id} product={item} />
      ))}
    </div>
  );
}
