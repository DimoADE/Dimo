import fs from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

const BUILD_DIR = path.resolve(__dirname, '../../build');
const INSTALLER_DIR = path.join(BUILD_DIR, 'installer');

function readNsisFile(relPath: string): string {
  return fs.readFileSync(path.join(BUILD_DIR, relPath), 'utf8');
}

function collectNsisFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectNsisFiles(full));
    } else if (entry.name.endsWith('.nsi') || entry.name.endsWith('.nsh')) {
      results.push(full);
    }
  }
  return results;
}

function extractFunctionBody(source: string, fnName: string): string {
  const escaped = fnName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = source.match(
    new RegExp(`^Function\\s+${escaped}\\b([\\s\\S]*?)^FunctionEnd\\b`, 'm')
  );
  if (!match) {
    throw new Error(`Function ${fnName} not found`);
  }
  return match[1];
}

function stripNsisComments(source: string): string[] {
  return source
    .split(/\r?\n/)
    .map((line) => line.replace(/^\s*(?:;|#).*$/, '').trim())
    .filter((line) => line.length > 0);
}

describe('Windows NSIS installer legacy InstallLocation sanitization & recovery (#142)', () => {
  const installerNsi = readNsisFile('installer.nsi');
  const hooksNsh = readNsisFile('installer/hooks.nsh');
  const pathsNsh = readNsisFile('installer/paths.nsh');
  const pagesNsh = readNsisFile('installer/pages.nsh');

  it('wires paths.nsh into hooks.nsh before pages.nsh as the single source of truth', () => {
    const pathsIdx = hooksNsh.indexOf('!include "${__FILEDIR__}\\paths.nsh"');
    const pagesIdx = hooksNsh.indexOf('!include "${__FILEDIR__}\\pages.nsh"');
    expect(pathsIdx).toBeGreaterThan(-1);
    expect(pagesIdx).toBeGreaterThan(pathsIdx);

    expect(pathsNsh).toContain('!ifndef DIMO_INSTALLER_PATHS');
    expect(pathsNsh).toContain('Function DimoSanitizeInstallPath');
    expect(pathsNsh).toContain('!macro DimoSanitizeInstallPath var');
    expect(pathsNsh).toContain('Function DimoValidateInstallPath');
    expect(pathsNsh).toContain('!macro DimoValidateInstallPath pathVar statusVar');
  });

  it('sanitizes/validates every InstallLocation registry read across all NSIS scripts', () => {
    const nsisFiles = collectNsisFiles(BUILD_DIR);
    expect(nsisFiles.length).toBeGreaterThan(0);

    const violations: string[] = [];
    let totalInstallLocationReads = 0;

    for (const file of nsisFiles) {
      const lines = fs.readFileSync(file, 'utf8').split(/\r?\n/);
      for (let i = 0; i < lines.length; i += 1) {
        const match = lines[i].match(
          /^\s*ReadRegStr\s+(\$\w+)\s+.*"InstallLocation"\s*$/
        );
        if (!match) continue;
        totalInstallLocationReads += 1;
        const targetVar = match[1];
        const lookahead = lines.slice(i + 1, i + 5).join('\n');
        const sanitizedPattern = new RegExp(
          `!insertmacro\\s+Dimo(?:Validate|Sanitize)InstallPath\\s+\\${targetVar}\\b`
        );
        if (!sanitizedPattern.test(lookahead)) {
          violations.push(
            `${path.relative(BUILD_DIR, file)}:${i + 1} reads InstallLocation into ${targetVar} without DimoValidateInstallPath/DimoSanitizeInstallPath`
          );
        }
      }
    }

    // Covers .onInit (Electron + legacy Tauri), Section install (legacy Tauri),
    // and DimoDetectExisting (Electron + legacy Tauri).
    expect(totalInstallLocationReads).toBe(5);
    expect(violations).toEqual([]);
  });

  it('sanitizes surrounding quotes, whitespace, and trailing slashes without mangling internal spaces', () => {
    const sanitizeBody = extractFunctionBody(pathsNsh, 'DimoSanitizeInstallPath');

    // Strips leading and trailing literal double quotes and ASCII whitespace
    expect(sanitizeBody).toContain('StrCpy $R1 $R0 1');
    expect(sanitizeBody).toContain('StrCpy $R1 $R0 1 -1');
    expect(sanitizeBody).toContain('${OrIf} $R1 == \'"\'');
    expect(sanitizeBody).toContain('${If} $R1 == " "');
    expect(sanitizeBody).toContain('${OrIf} $R1 == "$\\t"');

    // Strips trailing path separators while keeping bare drive roots (<= 3 chars) intact
    expect(sanitizeBody).toContain('${If} $R2 <= 3');
    expect(sanitizeBody).toContain('${If} $R1 == "\\"');
    expect(sanitizeBody).toContain('${OrIf} $R1 == "/"');

    // Preserves caller registers via Exch/Push/Pop
    expect(sanitizeBody).toContain('Exch $R0');
    expect(sanitizeBody).toContain('Push $R1');
    expect(sanitizeBody).toContain('Push $R2');
    expect(sanitizeBody).toContain('Pop $R2');
    expect(sanitizeBody).toContain('Pop $R1');
  });

  it('validates paths through DimoValidateInstallPath in .onInit, DimoDetectExisting, and DimoPageMainLeave', () => {
    const validateBody = extractFunctionBody(pathsNsh, 'DimoValidateInstallPath');
    expect(validateBody).toContain('Call DimoSanitizeInstallPath');
    expect(validateBody).toContain('kernel32::GetFullPathNameW');
    expect(validateBody).toContain('kernel32::GetDriveTypeW');
    // Rejects illegal Windows path characters including stray internal quotes
    expect(validateBody).toContain('${If} $R6 == \'"\'');
    expect(validateBody).toContain('${OrIf} $R6 == "*"');
    // Rejects existing regular files
    expect(validateBody).toContain('${IfNot} ${FileExists} "$R1\\*.*"');
    expect(validateBody).toContain('${AndIf} ${FileExists} "$R1"');

    const onInitBody = extractFunctionBody(installerNsi, '.onInit');
    expect(onInitBody).toContain('!insertmacro DimoValidateInstallPath $0 $1');
    // Falls back to default per-user dir when registry path is invalid
    expect(onInitBody).toContain('${If} $1 == "ok"');
    expect(onInitBody).toContain('SHGetKnownFolderPath');
    // Also sanitizes explicit /D= override
    expect(onInitBody).toContain('!insertmacro DimoGetDParameter $R0');
    expect(onInitBody).toContain('!insertmacro DimoSanitizeInstallPath $R0');

    const detectBody = extractFunctionBody(pagesNsh, 'DimoDetectExisting');
    expect(detectBody).toContain(
      '!insertmacro DimoValidateInstallPath $DimoExistingDir $DimoT0'
    );
  });

  it('never traps the user on the existing/welcome view if path validation fails', () => {
    const leaveBody = extractFunctionBody(pagesNsh, 'DimoPageMainLeave');
    expect(leaveBody).toContain(
      '!insertmacro DimoValidateInstallPath $DimoT0 $DimoT1'
    );

    // Both DIMO_PATH_INVALID and DIMO_PATH_NOT_EMPTY recover to the editable "location" phase
    const recoveryTransitions = leaveBody.match(
      /\$\{If\}\s+\$DimoPhase\s+!=\s+"location"[\s\S]*?StrCpy\s+\$DimoPhase\s+"location"[\s\S]*?Call\s+DimoApplyPhase/g
    );
    expect(recoveryTransitions?.length).toBe(2);

    // Back button from location returns to "existing" when an existing install was detected
    const backBody = extractFunctionBody(pagesNsh, 'DimoOnBack');
    expect(backBody).toContain('${If} $DimoHasExisting = 1');
    expect(backBody).toContain('StrCpy $DimoPhase "existing"');
    expect(backBody).toContain('StrCpy $DimoPhase "welcome"');
  });

  it('guards uninstall directory cleanup against empty $DimoExistingDir', () => {
    expect(installerNsi).toContain('${If} $DimoExistingDir != ""');
    expect(installerNsi).toMatch(
      /\$\{If\}\s+\$DimoExistingDir\s+!=\s+""\s*\r?\n\s*Delete\s+"\$DimoExistingDir\\\$\{UNINSTALL_FILENAME\}"/
    );
  });

  it('keeps NSIS control-flow, macro, and function blocks balanced in modified scripts', () => {
    const targets = [
      path.join(BUILD_DIR, 'installer.nsi'),
      path.join(INSTALLER_DIR, 'hooks.nsh'),
      path.join(INSTALLER_DIR, 'paths.nsh'),
      path.join(INSTALLER_DIR, 'pages.nsh'),
    ];

    const violations: string[] = [];

    for (const file of targets) {
      const lines = stripNsisComments(fs.readFileSync(file, 'utf8'));
      const counters = {
        func: 0,
        macro: 0,
        preprocIf: 0,
        logicIf: 0,
        logicLoop: 0,
      };

      for (const line of lines) {
        if (/^Function\b/i.test(line)) counters.func += 1;
        else if (/^FunctionEnd\b/i.test(line)) counters.func -= 1;

        if (/^!macro\b/i.test(line)) counters.macro += 1;
        else if (/^!macroend\b/i.test(line)) counters.macro -= 1;

        if (/^!(?:if|ifdef|ifndef|ifmacrodef|ifmacrondef)\b/i.test(line)) {
          counters.preprocIf += 1;
        } else if (/^!endif\b/i.test(line)) {
          counters.preprocIf -= 1;
        }

        if (/^\$\{(?:If|IfNot)\}\b/i.test(line)) counters.logicIf += 1;
        else if (/^\$\{EndIf\}\b/i.test(line)) counters.logicIf -= 1;

        if (/^\$\{(?:Do|DoWhile|DoUntil)\}\b/i.test(line)) {
          counters.logicLoop += 1;
        } else if (/^\$\{(?:Loop|LoopWhile|LoopUntil)\}\b/i.test(line)) {
          counters.logicLoop -= 1;
        }
      }

      for (const [kind, depth] of Object.entries(counters)) {
        if (depth !== 0) {
          violations.push(
            `${path.relative(BUILD_DIR, file)} has unbalanced ${kind} blocks (net=${depth})`
          );
        }
      }
    }

    expect(violations).toEqual([]);
  });
});
