<script lang="ts">
  // The app's mark. A placeholder until the logo is chosen; the tray and
  // window icons use the same shape.
  let { size = 64 }: { size?: number } = $props()
</script>

<svg width={size} height={size} viewBox="0 0 256 256" aria-hidden="true">
  <rect x="16" y="16" width="224" height="224" rx="48" fill="var(--accent)" />
  <rect x="64" y="104" width="128" height="48" rx="24" fill="var(--accent-text)" opacity="0.9" />
</svg>
