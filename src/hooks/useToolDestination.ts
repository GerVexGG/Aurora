import { createContext, useContext, useLayoutEffect } from "react";
import type { Destination, DestinationPanes, Tool } from "../lib/toolDirectory";

export const ToolNavigation = createContext<(destination:Destination,tool?:Tool)=>void>(()=>{});
export const ToolDestinationContext = createContext<Destination | null>(null);
export function useToolDestination<T extends keyof DestinationPanes>(tab:T, accept:(pane:DestinationPanes[T])=>void) {
  const destination=useContext(ToolDestinationContext);
  useLayoutEffect(()=>{
    if(destination?.tab===tab&&destination.pane) accept(destination.pane as DestinationPanes[T]);
  },[accept,destination,tab]);
}
