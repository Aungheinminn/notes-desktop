import icons from "../icons.json";

export type IconName = keyof typeof icons;

export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  const [width, paths] = icons[name] as [number, [string, number][]];
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={width} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {paths.map(([d, filled]) => <path key={d} d={d} fill={filled ? "currentColor" : undefined} />)}
    </svg>
  );
}
