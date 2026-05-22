export function ChainProofBadge({ verified }: { verified: boolean }) {
  return <span>{verified ? 'Verified' : 'Unverified'}</span>;
}
