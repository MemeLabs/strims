import type { LoaderDefinitionFunction } from "webpack";
declare const PROFILES: readonly ["dev", "release-wasm"];
type Profile = (typeof PROFILES)[number];
interface Options {
    /** "release-wasm" builds with `--locked`. */
    profile: Profile;
    features?: string[];
}
/**
 * A webpack loader for a wasm crate's Cargo.toml. It returns a module that
 * re-exports the crate's wasm-bindgen `--target web` glue, built into
 * `<target dir>/<crate>-web/<profile>[+feature…]/`.
 */
declare const strimsWasmLoader: LoaderDefinitionFunction<Options>;
export default strimsWasmLoader;
