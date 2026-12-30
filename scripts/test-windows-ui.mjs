// npm run test:smoke (Windows, Node 24). DALZIP_SMOKE_SCREENSHOTS may name an output directory.
import assert from 'node:assert/strict';
import {execFileSync, spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync} from 'node:fs';
import {rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';

assert.equal(process.platform, 'win32', 'Windows WebView2가 필요합니다.');
// The Tauri identifier controls both the single-instance mutex and Windows known folders.
// Overriding APPDATA alone would allow requests to reach a running production instance.
const identifier = 'com.dalbear.dalzip.smoke.' + randomUUID();
const config = join(process.env.APPDATA, identifier);
const local = join(process.env.LOCALAPPDATA, identifier);
const screenshots = process.env.DALZIP_SMOKE_SCREENSHOTS;
const standalone = process.argv.includes('--standalone');
const overrides = {identifier, bundle: {resources: []}};
// Keep the regular debug executable untouched while sharing Cargo's compiled dependencies.
const buildDir = resolve(process.env.CARGO_TARGET_DIR || 'src-tauri/target');
const target = join(buildDir, 'ui-smoke');
execFileSync(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'build', '--debug',
    '--no-bundle', '--ci', '--config', JSON.stringify(overrides)], {
    stdio: 'inherit',
    env: {...process.env, CARGO_TARGET_DIR: target, CARGO_BUILD_BUILD_DIR: process.env.CARGO_BUILD_BUILD_DIR || buildDir}
});
const binary = join(target, 'debug', 'dalzip.exe');

const temp = mkdtempSync(join(tmpdir(), 'dalzip-smoke-'));
const exe = join(temp, 'dalzip.exe');
const profile = join(local, 'profile');
let child;
let endpoint;

async function until(check, description, timeout = 20000) {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
        assert.equal(child.exitCode, null, 'DalZip이 예기치 않게 종료되었습니다.');
        const result = await check();
        if (result) return result;
        await delay(100);
    }
    throw new Error('시간 초과: ' + description);
}

async function pages() {
    if (!endpoint) {
        const port = Number(readFileSync(join(profile, 'EBWebView', 'DevToolsActivePort'), 'utf8').split('\n')[0]);
        assert(Number.isInteger(port) && port > 0 && port < 65536);
        endpoint = 'http://127.0.0.1:' + port + '/json/list';
    }
    const response = await fetch(endpoint, {signal: AbortSignal.timeout(2000)});
    return (await response.json()).filter(target => target.type === 'page');
}

// Only one outstanding command per socket. Ignore unrequested CDP events.
async function connect(progress = false) {
    let diagnostic = '';
    const target = await until(async () => {
        let targets;
        try {
            targets = await pages();
            diagnostic = 'WebView2 pages: ' + JSON.stringify(targets.map(page => page.url));
        } catch (error) {
            diagnostic = 'WebView2 connection: ' + (error.cause?.code ?? error.message);
            return;
        }
        return targets.find(({url}) => {
            const {hostname, pathname} = new URL(url);
            return hostname === 'tauri.localhost' && (progress ? pathname === '/progress.html' : ['/', '/index.html'].includes(pathname));
        });
    }, progress ? '작업 창' : '기본 창', progress ? 20000 : 60000)
        .catch(error => { throw new Error(diagnostic, {cause: error}); });
    const ws = new WebSocket(target.webSocketDebuggerUrl);
    await once(ws, 'open', {signal: AbortSignal.timeout(5000)});
    let id = 0;
    async function send(method, params = {}) {
        ws.send(JSON.stringify({id: ++id, method, params}));
        const signal = AbortSignal.timeout(8000);
        for (;;) {
            const [event] = await once(ws, 'message', {signal});
            const message = JSON.parse(event.data);
            if (message.id !== id) continue;
            if (message.error) throw new Error(message.error.message);
            return message.result;
        }
    }
    async function run(fn, ...args) {
        const expression = '(' + fn + ')(...' + JSON.stringify(args) + ')';
        const {result, exceptionDetails} = await send('Runtime.evaluate', {expression, returnByValue: true});
        if (exceptionDetails) throw new Error(result.description || exceptionDetails.text);
        return result.value;
    }
    return {
        run,
        wait: selector => until(() => run(s => !!document.querySelector(s), selector), selector),
        click: selector => run(s => document.querySelector(s).click(), selector),
        change: (selector, value) => run((s, v) => {
            const input = document.querySelector(s);
            input.value = v;
            if (input.value !== v) throw new Error(s + ' 지원하지 않는 값');
            input.dispatchEvent(new Event('input', {bubbles: true}));
            input.dispatchEvent(new Event('change', {bubbles: true}));
        }, selector, value),
        async capture(name) {
            if (!screenshots) return;
            mkdirSync(screenshots, {recursive: true});
            const {data} = await send('Page.captureScreenshot', {format: 'png'});
            writeFileSync(join(screenshots, name + '.png'), Buffer.from(data, 'base64'));
        },
        async closed() {
            await until(async () => !(await pages()).some(p => p.id === target.id), '작업 창 닫힘');
            ws.close();
        },
        disconnect: () => ws.close()
    };
}

// Hosted Windows runs the actual progress webviews without requiring a CDP
// listener. A successful window must write the result and close itself.
async function runStandalone(args) {
    child = spawn(exe, args, {cwd: temp, stdio: 'inherit', windowsHide: true});
    const [code] = await once(child, 'exit', {signal: AbortSignal.timeout(60000)});
    assert.equal(code, 0, args[0] + ' 종료 코드');
}

async function smoke() {
    copyFileSync(binary, exe);
    assert(readFileSync(exe).includes(identifier), '테스트용 앱 ID가 빌드에 포함되지 않았습니다.');
    mkdirSync(config);
    for (const op of ['compress', 'extract']) {
        writeFileSync(join(config, op + '-settings.json'), JSON.stringify({autoClose: standalone, openFolder: false}));
    }
    const big = 'alpha 문서.txt', small = 'z.txt';
    const source = name => join(temp, name);
    writeFileSync(source(big), '한글 텍스트\n'.repeat(400));
    writeFileSync(source(small), 'small');
    const zip = source('alpha 문서.zip');
    if (standalone) {
        await runStandalone(['--compress', source(big), source(small)]);
        const prefs = JSON.parse(readFileSync(join(config, 'preferences.json'), 'utf8'));
        assert(prefs.compressAutoClose && prefs.extractAutoClose && !prefs.compressOpenFolder && !prefs.extractOpenFolder);
        assert(existsSync(zip));
        console.log('PASS 기존 설정 이전, 다중 파일 ZIP 생성 및 자동 종료');
        await runStandalone(['--extract-to', zip]);
        for (const file of [big, small]) {
            assert.deepEqual(readFileSync(join(temp, 'alpha 문서', file)), readFileSync(source(file)));
        }
        console.log('PASS 이름 폴더에 ZIP 해제, 원본 바이트 일치 및 자동 종료');
        return;
    }
    // Let WebView2 bind an available local port before reading it from its private profile.
    const env = {...process.env, RUST_BACKTRACE: '1', WEBVIEW2_USER_DATA_FOLDER: profile,
        WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-address=127.0.0.1 --remote-debugging-port=0 --disable-gpu'};
    const options = {env, cwd: temp, windowsHide: true};
    child = spawn(exe, [], {...options, stdio: 'inherit'});
    await once(child, 'spawn');
    // Exercise the same second-instance forwarding path used by Explorer.
    const open = (...args) => execFileSync(exe, args, {...options, timeout: 15000});
    const main = await connect();
    await main.wait('.update-banner');
    await main.wait('.home .drop-zone #open-main');
    await main.capture('home');
    await main.click('.home [data-page="create"]');
    await main.wait('#advanced:not([open])');
    await main.capture('create');
    await main.click('[data-page="settings"]');
    await main.wait('#compress-open-folder');
    assert.deepEqual(await main.run(() => ['compress', 'extract'].map(op =>
        document.querySelector('#' + op + '-open-folder').checked)), [false, false]);
    await main.wait('html[data-palette="dark"]');
    await main.capture('settings-dark');
    await main.change('#theme', 'system');
    await main.wait('html[data-theme="system"]');
    assert(await main.run(() => document.documentElement.dataset.palette ===
        (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark')));
    await main.change('#theme', 'contrast');
    await main.wait('html[data-palette="contrast"]');
    await main.capture('contrast');
    await main.change('#theme', 'light');
    await main.change('#text-size', 'larger');
    await main.wait('html[data-palette="light"][data-text-size="larger"]');
    await until(() => {
        const path = join(config, 'preferences.json');
        if (!existsSync(path)) return false;
        const prefs = JSON.parse(readFileSync(path, 'utf8'));
        return prefs.theme === 'light' && prefs.textSize === 'larger' &&
            prefs.compressOpenFolder === false && prefs.extractOpenFolder === false;
    }, '기존 완료 설정과 화면 설정 저장');
    await main.capture('settings');
    console.log('PASS 기존 완료 설정 이전 및 테마와 글자 크기 저장');

    async function done(page, name) {
        await page.wait('html[data-palette="light"][data-text-size="larger"] #auto-close');
        await page.capture(name);
        assert.deepEqual(await page.run(() => {
            const button = document.querySelector('[data-action="close"]').getBoundingClientRect();
            return [document.querySelector('#open-folder').checked, button.bottom <= innerHeight && button.width > 0];
        }), [false, true], name + ' 완료 창 설정과 닫기 버튼 표시');
    }
    open('--compress', source(big), source(small));
    const compress = await connect(true);
    await done(compress, 'compress');
    assert(existsSync(zip));
    await compress.click('#auto-close');
    await compress.closed();
    await main.wait('#compress-auto-close:checked');
    await main.click('#compress-auto-close');
    console.log('PASS 다중 파일 ZIP 생성, 자동 닫기 및 기본 창과의 설정 동기화');

    open(zip);
    await main.wait('#entries .file-row input.row-check');
    const rows = () => main.run(() => Array.from(document.querySelectorAll('#entries .file-row'),
        row => [row.querySelector('b').textContent, row.querySelector('.row-check').checked]));
    assert.deepEqual(await rows(), [[big, false], [small, false]]);
    await main.click('#entries .row-check');
    await main.click('[data-sort="size"]');
    assert.deepEqual(await rows(), [[small, false], [big, true]]);
    await main.capture('archive');
    await main.click('[data-sort="size"]');
    assert.deepEqual(await rows(), [[big, true], [small, false]]);
    console.log('PASS 압축 파일 정렬 방향과 선택 항목 유지');

    open('--extract-to', zip);
    const extract = await connect(true);
    await done(extract, 'extract');
    for (const file of [big, small]) {
        assert.deepEqual(readFileSync(join(temp, 'alpha 문서', file)), readFileSync(source(file)));
    }
    await extract.click('[data-action="close"]');
    await extract.closed();
    console.log('PASS 이름 폴더에 ZIP 해제, 원본 바이트 일치 및 창 닫기');

    open('--compress-options', source(small));
    const custom = await connect(true);
    await custom.wait('#quick-options');
    await custom.change('#quick-format', 'tar.gz');
    await custom.wait('#quick-protection[hidden] #quick-password');
    await custom.wait('#quick-format:enabled');
    await custom.change('#quick-format', '7z');
    await until(() => custom.run(() => document.querySelector('#quick-output').value.endsWith('.7z')), '7z 출력 경로');
    await custom.change('#quick-level', '6');
    await custom.capture('options');
    const password = 'smoke-password';
    await custom.change('#quick-password', password);
    await custom.click('#quick-start');
    await custom.wait('#quick-error:not(:empty)');
    assert(!existsSync(source('z.7z')));
    await custom.change('#quick-confirm', password);
    await custom.click('#quick-start');
    await done(custom, 'encrypted');
    const encrypted = source('z.7z');
    assert(existsSync(encrypted));
    assert(!readFileSync(join(config, 'preferences.json'), 'utf8').includes(password));
    await custom.click('[data-action="close"]');
    await custom.closed();
    open('--extract-to', encrypted);
    const unlock = await connect(true);
    await unlock.wait('[data-password-cancel]');
    await unlock.capture('password');
    await unlock.click('[data-password-cancel]');
    await unlock.wait('[data-action="retry"]');
    assert(!existsSync(source('z')));
    await unlock.click('[data-action="retry"]');
    await unlock.wait('dialog[open] input[name="password"]');
    await unlock.change('dialog[open] input[name="password"]', password);
    await unlock.click('dialog[open] button[type="submit"]');
    await done(unlock, 'unlocked');
    assert.deepEqual(readFileSync(join(temp, 'z', small)), readFileSync(source(small)));
    await unlock.click('[data-action="close"]');
    await unlock.closed();
    console.log('PASS 7z 암호 압축, 암호 입력 취소와 재시도 및 원본 일치');

    await main.click('[data-page="settings"]');
    await main.click('#show-compress-options');
    await until(() => JSON.parse(readFileSync(join(config, 'preferences.json'), 'utf8')).showCompressOptions,
        '우클릭 옵션 항상 표시 저장');
    open('--compress', source(small));
    const prompted = await connect(true);
    await prompted.wait('#quick-options');
    await prompted.click('#quick-cancel');
    await prompted.wait('[data-action="retry"]');
    assert(!existsSync(source('z.zip')));
    await prompted.click('[data-action="close"]');
    await prompted.closed();
    console.log('PASS 일반 압축에서 옵션 항상 표시 및 생성 전 취소');
    await main.click('[data-window="close"]');
    main.disconnect();
    if (child.exitCode === null) await once(child, 'exit', {signal: AbortSignal.timeout(10000)});
    assert.equal(child.exitCode, 0);
}

// AbortSignal.timeout alone doesn't keep Node alive when WebView2 unexpectedly
// disappears mid-command. Keep a deadline so these errors also run cleanup.
let deadline;
try {
    await Promise.race([
        smoke(),
        new Promise((_, reject) => {
            deadline = setTimeout(() => reject(new Error('앱 UI 검증 제한 시간 초과')), 180000);
        })
    ]);
} catch (error) {
    if (process.env.GITHUB_ACTIONS && child?.exitCode === null) {
        const inspect = "Get-Process -Id " + child.pid +
            " | Format-List Id,SessionId,MainWindowTitle,Responding; " +
            "Get-Process msedgewebview2 -ErrorAction SilentlyContinue | Format-Table Id,SessionId,CPU";
        console.error('Profile:', existsSync(local), 'preferences:', existsSync(join(config, 'preferences.json')));
        try { execFileSync('pwsh', ['-NoProfile', '-Command', inspect], {stdio: 'inherit', timeout: 10000}); }
        catch { /* Preserve the original failure. */ }
    }
    throw error;
} finally {
    clearTimeout(deadline);
    if (child?.exitCode === null && child.kill()) await once(child, 'exit', {signal: AbortSignal.timeout(5000)});
    for (const path of [config, local, temp]) {
        // WebView2 may retain open profile files for a short period after its host exits.
        await rm(path, {recursive: true, force: true, maxRetries: 10, retryDelay: 200});
    }
}
