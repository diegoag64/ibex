// Windows environment names and drive-relative paths.
export function init() {
  return function createEnvNames(host, envObj, platform) {
    // JS uppercasing merges distinct Windows names such as sharp S and SS.
    const asciiName = /^[\x00-\x7f]*$/;
    function envNamesEqual(a,b) {
      if (a === b) return true;
      if (a.length !== b.length) return false;
      if (asciiName.test(a) && asciiName.test(b)) return a.toUpperCase() === b.toUpperCase();
      return host.envNamesEqual(a,b);
    }
    const envKey = key => typeof key === "string" && platform() === "win32"
      ? Object.getOwnPropertyNames(envObj).find(k => envNamesEqual(k,key)) ?? key : key;
    function rememberDrive(key,value) {
      Object.defineProperty(envObj,envKey(key),{value,writable:true,configurable:true});
    }
    function expandDrivePath(path) {
      if (platform() !== "win32" || !/^[a-z]:(?![\\/])/i.test(path)) return path;
      // Keep active-drive names relative for VFS lookup. Windows resolves
      // them against the current directory when the disk operation runs.
      if (host.cwd().slice(0,2).toUpperCase() === path.slice(0,2).toUpperCase()) return path;
      const base = envObj[envKey("=" + path.slice(0,2))];
      return base ? base + (base.endsWith("\\") ? "" : "\\") + path.slice(2) : path;
    }
    return {envNamesEqual, envKey, rememberDrive, expandDrivePath};
  };
}
