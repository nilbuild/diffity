import { createContext, useContext } from 'react';

export const TreePrContext = createContext<number | null>(null);

export function useTreePr(): number | null {
  return useContext(TreePrContext);
}
