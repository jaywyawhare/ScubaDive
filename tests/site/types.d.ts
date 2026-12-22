type Track = (name: string, data: Record<string, string | number>) => void;

interface Window {
  SCUBADIVE: { repo: string; umamiId: string; umamiScript: string };
  track: Track;
  umami?: { track: Track };
}

interface EventTarget {
  closest(selector: string): HTMLElement | null;
  dataset: DOMStringMap;
}

interface Scene {
  w: number;
  h: number;
  text: number;
  size: number;
  scale: number;
  left: number;
  top: number;
  wide: boolean;
  water: Float32Array;
  image: ImageData;
  out: Uint32Array;
}
