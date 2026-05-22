export function QualityBadge({ score, grade }: { score?: number | null; grade?: string | null }) {
  return <span>{grade ?? score ?? 'N/A'}</span>;
}
