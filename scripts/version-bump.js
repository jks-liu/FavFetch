#!/usr/bin/env node
"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const ROOT = path.resolve(__dirname, "..");
const VERSION_PATTERN = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const RELEASE_TYPES = new Set(["major", "minor", "patch"]);

function usage() {
  return `Usage:
  npm run version:bump
  npm run version:bump -- patch [--build|--no-build]
  npm run version:bump -- minor [--build|--no-build]
  npm run version:bump -- major [--build|--no-build]
  npm run version:bump -- <version> [--build|--no-build]
  npm run version:bump -- current

Examples:
  # 0.1.1 -> 0.1.2 (default)
  npm run version:bump

  # Bump and build the Tauri installer/application
  npm run version:bump -- patch --build

  # Or choose the release level explicitly
  npm run version:bump -- minor
  npm run version:bump -- major

  # Or set an exact version
  npm run version:bump -- 1.0.0

  # Explicitly skip the build (the default behavior)
  npm run version:bump -- patch --no-build

  # Show the current version without changing files
  npm run version:bump -- current

The legacy --set, --major, --minor, and --patch forms remain supported.`;
}

function parseVersion(value) {
  const raw = String(value || "");
  const match = raw.match(VERSION_PATTERN);
  if (!match) {
    throw new Error(`Invalid version "${raw}". Expected MAJOR.MINOR.PATCH.`);
  }
  const parts = match.slice(1).map(Number);
  if (parts.some(part => !Number.isSafeInteger(part))) {
    throw new Error(`Version "${raw}" contains a number that is too large.`);
  }
  return { major: parts[0], minor: parts[1], patch: parts[2] };
}

function formatVersion(version) {
  return `${version.major}.${version.minor}.${version.patch}`;
}

function incrementVersion(current, releaseType) {
  const next = { ...current };
  if (releaseType === "major") {
    next.major += 1;
    next.minor = 0;
    next.patch = 0;
  } else if (releaseType === "minor") {
    next.minor += 1;
    next.patch = 0;
  } else {
    next.patch += 1;
  }
  return next;
}

function parseArgs(argv) {
  const options = { operation: null, build: false, buildSpecified: false };

  function setOperation(operation) {
    if (options.operation) {
      throw new Error("Choose exactly one version operation.");
    }
    options.operation = operation;
  }

  function setBuild(value) {
    if (options.buildSpecified && options.build !== value) {
      throw new Error("Use only one of --build and --no-build.");
    }
    options.build = value;
    options.buildSpecified = true;
  }

  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--help" || argument === "-h") {
      return { help: true };
    }
    if (argument === "--build") {
      setBuild(true);
      continue;
    }
    if (argument === "--no-build") {
      setBuild(false);
      continue;
    }
    if (argument === "current") {
      setOperation({ type: "current" });
      continue;
    }
    if (argument === "--set" || argument === "-s") {
      const value = argv[++index];
      if (!value) {
        throw new Error("--set requires a version value.");
      }
      setOperation({ type: "set", value });
      continue;
    }
    if (argument.startsWith("--set=")) {
      setOperation({ type: "set", value: argument.slice("--set=".length) });
      continue;
    }
    if (argument === "--major" || argument === "--minor" || argument === "--patch") {
      setOperation({ type: argument.slice(2) });
      continue;
    }
    if (argument === "set") {
      const value = argv[++index];
      if (!value) {
        throw new Error("set requires a version value.");
      }
      setOperation({ type: "set", value });
      continue;
    }
    if (RELEASE_TYPES.has(argument)) {
      setOperation({ type: argument });
      continue;
    }
    if (!argument.startsWith("-") && !options.operation) {
      setOperation({ type: "set", value: argument });
      continue;
    }
    throw new Error(`Unknown argument "${argument}".`);
  }

  if (!options.operation) options.operation = { type: "patch" };
  return options;
}

function readJson(filePath) {
  try {
    return JSON.parse(fs.readFileSync(filePath, "utf8"));
  } catch (error) {
    throw new Error(`Unable to read ${path.relative(ROOT, filePath)}: ${error.message}`);
  }
}

function readProjectFiles() {
  const packageJsonPath = path.join(ROOT, "package.json");
  const packageLockPath = path.join(ROOT, "package-lock.json");
  const cargoPath = path.join(ROOT, "src-tauri", "Cargo.toml");
  const cargoLockPath = path.join(ROOT, "src-tauri", "Cargo.lock");
  const tauriConfigPath = path.join(ROOT, "src-tauri", "tauri.conf.json");
  const packageJson = readJson(packageJsonPath);
  const packageLock = readJson(packageLockPath);
  const tauriConfig = readJson(tauriConfigPath);
  const cargo = fs.readFileSync(cargoPath, "utf8");
  const cargoLock = fs.readFileSync(cargoLockPath, "utf8");
  const packageLockRoot = packageLock.packages && packageLock.packages[""];

  if (!packageLockRoot) {
    throw new Error("package-lock.json does not contain the root package entry.");
  }
  if (!packageJson.version || !packageLock.version || !packageLockRoot.version || !tauriConfig.version) {
    throw new Error("One or more project version fields are missing.");
  }

  const cargoMatch = cargo.match(/(\[package\][\s\S]*?\nversion\s*=\s*")[^"]+("\s*(?:\r?\n|$))/);
  const cargoLockMatch = cargoLock.match(/(\[\[package\]\]\s*name\s*=\s*"favfetch"\s*version\s*=\s*")[^"]+("\s*(?:\r?\n|$))/);
  if (!cargoMatch || !cargoLockMatch) {
    throw new Error("Unable to find the package version in Cargo metadata.");
  }

  return {
    paths: { packageJsonPath, packageLockPath, cargoPath, cargoLockPath, tauriConfigPath },
    packageJson,
    packageLock,
    packageLockRoot,
    tauriConfig,
    cargo,
    cargoLock,
    versions: {
      packageJson: packageJson.version,
      packageLock: packageLock.version,
      packageLockRoot: packageLockRoot.version,
      cargo: cargoMatch[0].match(/version\s*=\s*"([^"]+)"/)[1],
      cargoLock: cargoLockMatch[0].match(/version\s*=\s*"([^"]+)"/)[1],
      tauriConfig: tauriConfig.version
    }
  };
}

function replaceVersionField(content, version, occurrence, filePath) {
  let seen = 0;
  let replaced = false;
  const updated = content.replace(/^([ \t]*"version"[ \t]*:[ \t]*")[^"]+("[ \t]*(?:,[ \t]*)?(?:\r?\n|$))/gm, (match, prefix, suffix) => {
    if (seen++ !== occurrence) return match;
    replaced = true;
    return `${prefix}${version}${suffix}`;
  });
  if (!replaced) {
    throw new Error(`Unable to find version field ${occurrence + 1} in ${path.relative(ROOT, filePath)}.`);
  }
  return updated;
}

function assertVersionsMatch(versions) {
  const entries = Object.entries(versions);
  const expected = entries[0][1];
  const mismatches = entries.filter(([, version]) => version !== expected);
  if (mismatches.length) {
    const details = entries.map(([name, version]) => `${name}=${version}`).join(", ");
    throw new Error(`Project version fields are inconsistent: ${details}. Use --set to synchronize them.`);
  }
}

function updateVersions(files, version) {
  const cargoPattern = /(\[package\][\s\S]*?\nversion\s*=\s*")[^"]+("\s*(?:\r?\n|$))/;
  const cargoLockPattern = /(\[\[package\]\]\s*name\s*=\s*"favfetch"\s*version\s*=\s*")[^"]+("\s*(?:\r?\n|$))/;
  const packageJson = fs.readFileSync(files.paths.packageJsonPath, "utf8");
  const packageLock = fs.readFileSync(files.paths.packageLockPath, "utf8");
  const tauriConfig = fs.readFileSync(files.paths.tauriConfigPath, "utf8");
  const updatedPackageJson = replaceVersionField(packageJson, version, 0, files.paths.packageJsonPath);
  let updatedPackageLock = replaceVersionField(packageLock, version, 0, files.paths.packageLockPath);
  updatedPackageLock = replaceVersionField(updatedPackageLock, version, 1, files.paths.packageLockPath);
  const updatedTauriConfig = replaceVersionField(tauriConfig, version, 0, files.paths.tauriConfigPath);
  files.cargo = files.cargo.replace(cargoPattern, `$1${version}$2`);
  files.cargoLock = files.cargoLock.replace(cargoLockPattern, `$1${version}$2`);
  fs.writeFileSync(files.paths.packageJsonPath, updatedPackageJson, "utf8");
  fs.writeFileSync(files.paths.packageLockPath, updatedPackageLock, "utf8");
  fs.writeFileSync(files.paths.cargoPath, files.cargo, "utf8");
  fs.writeFileSync(files.paths.cargoLockPath, files.cargoLock, "utf8");
  fs.writeFileSync(files.paths.tauriConfigPath, updatedTauriConfig, "utf8");
}

function build() {
  const npm = process.platform === "win32" ? "npm.cmd" : "npm";
  const result = spawnSync(npm, ["run", "build"], { cwd: ROOT, stdio: "inherit" });
  if (result.error) {
    throw new Error(`Build failed to start: ${result.error.message}`);
  }
  if (result.status !== 0) {
    process.exitCode = result.status || 1;
  }
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    console.log(usage());
    return;
  }

  const files = readProjectFiles();
  const operation = options.operation;
  if (operation.type === "current") {
    if (options.build) {
      throw new Error("Cannot build when only displaying the current version.");
    }
    console.log(`Current version: ${files.versions.packageJson}`);
    if (new Set(Object.values(files.versions)).size > 1) {
      console.warn("Version sources are inconsistent:");
      Object.entries(files.versions).forEach(([name, version]) => console.warn(`  ${name}: ${version}`));
    }
    return;
  }
  let nextVersion;
  if (operation.type === "set") {
    nextVersion = formatVersion(parseVersion(operation.value));
  } else {
    assertVersionsMatch(files.versions);
    nextVersion = formatVersion(incrementVersion(parseVersion(files.versions.packageJson), operation.type));
  }

  updateVersions(files, nextVersion);
  console.log(`Version updated: ${files.versions.packageJson} -> ${nextVersion}`);
  if (options.build) {
    console.log("Running npm run build...");
    build();
  } else {
    console.log("Build skipped. Use --build to build after the version update.");
  }
}

try {
  main();
} catch (error) {
  console.error(`version-bump: ${error.message}`);
  console.error(usage());
  process.exitCode = 1;
}
