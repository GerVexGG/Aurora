import { useSyncExternalStore } from "react";
import { getAppearance, subscribeAppearance } from "../lib/auroraAppearance";
export const useAppearance=()=>useSyncExternalStore(subscribeAppearance,getAppearance,getAppearance);
