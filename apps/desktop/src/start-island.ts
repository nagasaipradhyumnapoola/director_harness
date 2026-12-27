import "@/lib/before";
import { loadLanguage } from "@/lib/language";

await loadLanguage();
await import("./island");
