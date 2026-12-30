import './style.css';
import './archive.css';
import { ArchiveList, columns, compressionRatio, type Entry, type SortKey } from './archive-list';
import { archiveDrop, archiveFilters, archiveLike, extensions } from './archive-drop';
import { initializeUpdater } from './updater';
import { initializePreferences, preferenceControls, preferences } from './preferences';
import { createFormats } from './compression';
import { getVersion } from '@tauri-apps/api/app';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { open, save } from '@tauri-apps/plugin-dialog';
import { e, name, stem, bytes, eta } from './format';
import { requestPassword } from './dialogs';
import { createIcons, FolderOpen, Archive, Plus, Settings2, ArrowUpRight, ArrowDownToLine, ChevronRight, Search, File, Folder, X, ShieldCheck, Check, ArrowLeft, LockKeyhole, LoaderCircle, Eye, EyeOff, TriangleAlert, Minus, Square, Copy } from 'lucide';
const icons = { FolderOpen, Archive, Plus, Settings2, ArrowUpRight, ArrowDownToLine, ChevronRight, Search, File, Folder, X, ShieldCheck, Check, ArrowLeft, LockKeyhole, LoaderCircle, Eye, EyeOff, TriangleAlert, Minus, Square, Copy };
const app = document.querySelector<HTMLDivElement>('#app')!;
const native = isTauri();
const appWindow = getCurrentWindow();
let maximized = false;
type Info = { format: string; sizeKnown: boolean; path: string; entries: Entry[]; totalSize: number; archiveSize: number };
type Outcome = { warning: string | null; path: string; bytes: number; seconds: number; files: number; parts: number };
type VerifyIssue = { name: string; error: string };
type VerifyReport = { path: string; format: string; checkedFiles: number; checkedBytes: number; ok: boolean; issues: VerifyIssue[] };
type Progress = { completed: number; total: number; elapsed: number; file: string };
type Recent = { path: string; name: string; date: string };
type ShellAction = 'open' | 'compress' | 'compress-options' | 'extract-here' | 'extract-named';
type BatchSummary = { success: number; failures: { name: string; error: string }[]; cancelled: number };
let page: 'home' | 'archive' | 'create' | 'settings' = 'home';
let info: Info | null = null, sources: string[] = [], busy = false, loading = false, os = 'macos';
let appVersion = '0.1.10', updating = false;
let checkForUpdates: ((manual?: boolean) => Promise<void>) | undefined;
let jobTitle = '', progress: Progress | null = null, outcome: Outcome | null = null, batchSummary: BatchSummary | null = null;
let format = 'zip';
let createPassword = '';
let createPasswordConfirm = '';
let showPasswords = false;
let zipCrypto = false;
let zipZstd = false;
let encryptHeader = false;
let splitMb = 0, advancedOpen = false;
let archiveEncoding = 'auto';
const selectedEntries = new Set<number>();
let listing = new ArchiveList([]);
const lastDestinationKey = 'dalzip-last-extract-folder';
const pageSize = 150;
let verifyReport: VerifyReport | null = null;
let archivePassword: string | null = null;
let trashAfter = localStorage.getItem('dalzip-trash-after') === 'true';
let query = '', offset = 0, level = 1, toastTimer: ReturnType<typeof setTimeout>;
let recent: Recent[] = [];
try { const saved = JSON.parse(localStorage.getItem('dalzip-recent') || '[]'); if (Array.isArray(saved)) recent = saved.filter(r => typeof r.path === 'string' && typeof r.name === 'string').slice(0, 8); } catch { /* 손상된 최근 기록은 빈 목록으로 시작합니다. */ }
let limit = Number(localStorage.getItem('dalzip-limit') || 20);
if (!Number.isInteger(limit) || limit < 1 || limit > 2048) limit = 20;
const icon = (n: string, cls = '') => `<i data-lucide="${n}" class="${cls}"></i>`;
const command = () => os === 'macos' ? '⌘' : 'Ctrl';
function drawIcons() { createIcons({ icons, attrs: { 'stroke-width': 1.7 } }); }
async function syncWindowState() {
    const value = await appWindow.isMaximized().catch(() => false);
    if (value === maximized) return;
    maximized = value;
    const button = document.querySelector<HTMLElement>('[data-window="maximize"]');
    if (!button) return;
    button.title = maximized ? '이전 크기로 복원' : '최대화';
    button.setAttribute('aria-label', button.title);
    button.innerHTML = icon(maximized ? 'Copy' : 'Square');
    drawIcons();
}
function titlebar() {
    const label = { home: '', archive: '압축 파일', create: '새 압축', settings: '설정' }[page];
    return `<header class="titlebar" data-tauri-drag-region>
        ${page !== 'home' ? `<button data-page="home" class="titlebar-action" title="홈" aria-label="홈">${icon('ArrowLeft')}</button>` : ''}
        <div class="titlebar-brand" data-tauri-drag-region><img src="/dalzip-icon.png" alt="" draggable="false">DalZip</div>
        ${label ? `<span class="titlebar-crumb" data-tauri-drag-region>${label}</span>` : ''}
        <div class="titlebar-drag" data-tauri-drag-region></div>
        ${page !== 'home' ? `<button id="quick-open" class="titlebar-action" title="압축 파일 열기" aria-label="압축 파일 열기">${icon('FolderOpen')}</button>` : ''}
        ${page === 'archive' || page === 'settings' ? `<button data-page="create" class="titlebar-action" title="새 압축" aria-label="새 압축">${icon('Plus')}</button>` : ''}
        ${page !== 'settings' ? `<button data-page="settings" class="titlebar-action" title="설정" aria-label="설정">${icon('Settings2')}</button>` : ''}
        <div class="win-controls">
            <button type="button" class="win-btn" data-window="minimize" title="최소화" aria-label="최소화">${icon('Minus')}</button>
            <button type="button" class="win-btn" data-window="maximize" title="${maximized ? '이전 크기로 복원' : '최대화'}" aria-label="${maximized ? '이전 크기로 복원' : '최대화'}">${icon(maximized ? 'Copy' : 'Square')}</button>
            <button type="button" class="win-btn close" data-window="close" title="닫기" aria-label="닫기">${icon('X')}</button>
        </div>
    </header>`;
}
function notify(message: string, error = false) {
    clearTimeout(toastTimer); const box = document.querySelector<HTMLElement>('#toast')!;
    box.textContent = message; box.className = `toast visible ${error ? 'error' : ''}`;
    toastTimer = setTimeout(() => box.classList.remove('visible'), error ? 12000 : 6500);
}
function ready() { if (!native) { notify('실제 파일 작업은 DalZip 데스크톱 앱에서 사용할 수 있습니다. 웹 화면은 디자인 미리보기입니다.'); return false; } return true; }
function remember(path: string) {
    recent = [{ path, name: name(path), date: new Date().toLocaleDateString('ko-KR') }, ...recent.filter(r => r.path !== path)].slice(0, 8);
    localStorage.setItem('dalzip-recent', JSON.stringify(recent));
}
function render() {
    const advanced = document.querySelector<HTMLDetailsElement>('#advanced');
    if (advanced) advancedOpen = advanced.open;
    app.innerHTML = `<div class="app-window">${titlebar()}<main class="page ${page}">
    ${page === 'home' ? home() : page === 'archive' ? archiveView() : page === 'create' ? createView() : settingsView()}
    </main></div><div id="job"></div><div id="toast" class="toast" role="status" aria-live="polite"></div>
    <div id="drop-overlay">${icon('ArrowDownToLine')}<h2>이곳에 놓아주세요</h2><p></p>
        <div id="drop-extract" hidden><strong>바로 압축 풀기</strong><span>원본 옆에 압축 파일 이름으로 새 폴더를 만듭니다.</span></div>
    </div>`;
    bind(); renderJob(); drawIcons();
}
function home() {
    return `<section class="start">
        <div class="drop-zone">
            ${icon('ArrowDownToLine')}
            <h1>파일이나 폴더를 여기에 놓으세요</h1>
            <div class="actions">
                <button class="button primary" id="open-main" title="${command()} O">${icon('FolderOpen')} 압축 파일 열기</button>
                <button class="button" data-page="create" title="${command()} N">${icon('Plus')} 새 압축</button>
            </div>
        </div>
        ${recent.length ? `<div class="section-heading"><h2>최근 파일</h2><button id="clear-recent" class="text-button">기록 지우기</button></div>
        <div class="recent-list">${recent.map((r, i) => `<button data-recent="${i}" class="recent-row" title="${e(r.path)}">
            ${icon('Archive')}<span class="truncate">${e(r.name)}</span><time>${e(r.date)}</time>
        </button>`).join('')}</div>` : ''}
    </section>`;
}
function selectedStats() {
    let size = 0;
    if (info) for (const index of selectedEntries) {
        const entry = info.entries[index];
        if (!entry.directory) size += entry.size;
    }
    return { count: selectedEntries.size, size };
}
function archiveView() {
    if (!info) return '<div class="empty-state"><h1>압축 파일을 열어주세요</h1><button id="empty-open" class="button primary">파일 선택</button></div>';
    const encoding = info.format === 'ZIP' ? `<label class="encoding">인코딩 <select id="encoding" aria-label="ZIP 파일 이름 인코딩"><option value="auto" ${archiveEncoding === 'auto' ? 'selected' : ''}>자동 감지</option><option value="cp949" ${archiveEncoding === 'cp949' ? 'selected' : ''}>CP949 (한국어)</option><option value="shift_jis" ${archiveEncoding === 'shift_jis' ? 'selected' : ''}>Shift-JIS (일본어)</option></select></label>` : '';
    const verdict = verifyReport ? `<div class="verify-result ${verifyReport.ok ? 'ok' : 'bad'}">${icon(verifyReport.ok ? 'Check' : 'TriangleAlert')}<div><strong>${verifyReport.ok ? '무결성 검사 통과' : `무결성 문제 ${verifyReport.issues.length}건 발견`}</strong><small>${e(verifyReport.format)} · ${verifyReport.checkedFiles.toLocaleString()}개 파일 · ${bytes(verifyReport.checkedBytes)}</small>${verifyReport.issues.length ? `<ul>${verifyReport.issues.slice(0, 20).map(issue => `<li><b>${e(issue.name)}</b> ${e(issue.error)}</li>`).join('')}</ul>` : ''}</div></div>` : '';
    return `<div class="archive-summary"><div class="archive-name">
        <h1 class="truncate" title="${e(info.path)}">${e(name(info.path))}</h1>
        <small>${info.entries.length.toLocaleString()}개 · ${bytes(info.archiveSize)}${info.sizeKnown ? ` · 해제 후 ${bytes(info.totalSize)}` : ''}</small>
    </div><div class="summary-actions"><button id="verify-archive" class="button" ${busy ? 'disabled' : ''}>${icon('ShieldCheck')} 무결성 검사</button><button id="extract" class="button primary" ${busy ? 'disabled' : ''}>${icon('ArrowDownToLine')} 모두 압축 해제</button></div></div>
    ${verdict}
    <div class="table-toolbar"><label class="search">${icon('Search')}<input id="search" placeholder="이름 또는 경로 검색" value="${e(query)}" aria-label="압축 파일 내부 검색"></label>${encoding}<label class="select-all"><input type="checkbox" id="select-filtered"> 전체 선택</label><span id="entry-count"></span><span id="selection-summary"></span><button id="extract-selected" class="button" hidden>선택 파일 풀기</button></div>
    <div class="file-table" role="table" aria-label="압축 파일 내용">
        <div class="table-head" role="row">${columns.map(([key, label]) => `<span role="columnheader"><button data-sort="${key}" title="${label} 정렬${key === 'ratio' ? ' · 원본 대비 절약된 용량 비율' : ''}">${label}</button></span>`).join('')}</div>
        <div id="entries" role="rowgroup"></div>
    </div>
    <div class="pagination"><button id="previous" class="text-button">${icon('ArrowLeft')} 이전</button><span id="page-number"></span><button id="next" class="text-button">다음 ${icon('ChevronRight')}</button></div>`;
}
function showEntryPage(start: number) {
    offset = Math.max(0, start);
    renderEntries();
    document.querySelector('.archive')!.scrollTop = 0;
}
function renderEntries() {
    if (page !== 'archive' || !info) return;
    const { entries, sizeKnown } = info;
    const filtered = listing.matching(query);
    if (offset >= filtered.length) offset = 0;
    const visible = filtered.slice(offset, offset + pageSize);
    const container = document.querySelector('#entries');
    if (!container) return;
    document.querySelectorAll<HTMLElement>('[data-sort]').forEach(button => {
        const heading = button.parentElement!;
        if (button.dataset.sort === listing.key) heading.setAttribute('aria-sort', listing.descending ? 'descending' : 'ascending');
        else heading.removeAttribute('aria-sort');
    });
    container.innerHTML = visible.map(index => {
        const v = entries[index], ratio = compressionRatio(v);
        return `<div class="file-row" role="row">
            <span role="cell" title="${e(v.name)}"><input type="checkbox" class="row-check" data-select="${index}" ${selectedEntries.has(index) ? 'checked' : ''} aria-label="${e(v.name)} 선택">${icon(v.directory ? 'Folder' : 'File', v.directory ? 'folder-color' : '')}<b>${e(v.name)}</b>${v.encrypted ? icon('LockKeyhole', 'lock') : ''}</span>
            <span role="cell">${v.directory || !sizeKnown ? '—' : bytes(v.size)}</span>
            <span role="cell">${v.directory || !v.compressed ? '—' : bytes(v.compressed)}</span>
            <span role="cell">${ratio === null ? '—' : `${ratio.toFixed(1)}%`}</span>
        </div>`;
    }).join('') || '<div class="no-results">일치하는 항목이 없습니다.</div>';
    document.querySelector('#entry-count')!.textContent = query ? `검색 결과 ${filtered.length.toLocaleString()}개` : '';
    document.querySelector<HTMLElement>('.pagination')!.hidden = filtered.length <= pageSize;
    document.querySelector('#page-number')!.textContent = `${Math.floor(offset / pageSize) + 1} / ${Math.max(1, Math.ceil(filtered.length / pageSize))}`;
    (document.querySelector('#previous') as HTMLButtonElement).disabled = offset === 0;
    (document.querySelector('#next') as HTMLButtonElement).disabled = offset + pageSize >= filtered.length;
    const master = document.querySelector<HTMLInputElement>('#select-filtered');
    if (master) {
        const selectedInFilter = filtered.reduce((count, index) => count + Number(selectedEntries.has(index)), 0);
        master.disabled = filtered.length === 0;
        master.checked = filtered.length > 0 && selectedInFilter === filtered.length;
        master.indeterminate = selectedInFilter > 0 && !master.checked;
    }
    const stats = selectedStats();
    const summary = document.querySelector('#selection-summary');
    if (summary) summary.textContent = stats.count ? `${stats.count.toLocaleString()}개 선택 · ${bytes(stats.size)}` : '';
    document.querySelector<HTMLElement>('#extract-selected')!.hidden = !stats.count;
    const extractSelected = document.querySelector<HTMLButtonElement>('#extract-selected');
    if (extractSelected) extractSelected.disabled = busy || stats.count === 0;
    drawIcons();
}
function selectEntry(index: number, checked: boolean) {
    if (!info) return;
    const entry = info.entries[index];
    if (!entry) return;
    if (entry.directory) {
        const prefix = entry.name.replaceAll('\\', '/').replace(/\/?$/, '/');
        info.entries.forEach((item, i) => {
            if (i === index || item.name.replaceAll('\\', '/').startsWith(prefix)) {
                if (checked) selectedEntries.add(i); else selectedEntries.delete(i);
            }
        });
    } else if (checked) selectedEntries.add(index); else selectedEntries.delete(index);
    renderEntries();
}
function selectFiltered(checked: boolean) {
    if (!info) return;
    for (const index of listing.matching(query)) {
        if (checked) selectedEntries.add(index); else selectedEntries.delete(index);
    }
    renderEntries();
}
function createView() {
    const supportsPassword = format === 'zip' || format === '7z';
    const isZip = format === 'zip';
    const splitOptions = [[0, '분할 안 함'], [64, '64 MiB'], [256, '256 MiB'], [1024, '1 GiB']] as const;
    return `<div class="source-actions">
        <button id="add-files" class="button">${icon('Plus')} 파일 추가</button>
        <button id="add-folder" class="button">${icon('FolderOpen')} 폴더 추가</button>
        ${sources.length ? `<span>${sources.length}개</span>` : ''}
    </div>
    <div class="source-list">${sources.length ? sources.map((s, i) => `<div class="source-row">${icon('File')}
        <span class="truncate" title="${e(s)}">${e(name(s))}</span>
        <button data-remove="${i}" class="icon-button" aria-label="${e(name(s))} 제거">${icon('X')}</button>
    </div>`).join('') : '<div class="source-empty">파일이나 폴더를 여기에 놓으세요</div>'}</div>
    <div class="compression-options"><label>압축 형식<select id="format">${createFormats.map(f => `<option value="${f}" ${format === f ? 'selected' : ''}>${f.toUpperCase()}</option>`).join('')}</select></label><label>압축 수준<select id="level"><option value="0" ${level === 0 ? 'selected' : ''}>저장만</option><option value="1" ${level === 1 ? 'selected' : ''}>빠르게</option><option value="6" ${level === 6 ? 'selected' : ''}>표준</option><option value="9" ${level === 9 ? 'selected' : ''}>최대 압축</option></select></label></div>
    <details id="advanced" ${advancedOpen ? 'open' : ''}>
        <summary>${supportsPassword ? '암호 및 분할 설정' : '분할 설정'}<span id="advanced-state"></span></summary>
        <div class="compression-options"><label>분할 크기<select id="split-size">${splitOptions.map(([value, label]) => `<option value="${value}" ${splitMb === value ? 'selected' : ''}>${label}</option>`).join('')}</select></label></div>
        ${supportsPassword ? `<div class="password-option"><div class="password-fields"><label>압축 암호<span class="password-input"><input id="archive-password" type="${showPasswords ? 'text' : 'password'}" value="${e(createPassword)}" placeholder="선택 사항" autocomplete="new-password"><button type="button" id="toggle-passwords" class="icon-button" aria-label="${showPasswords ? '암호 숨기기' : '암호 표시'}" title="${showPasswords ? '암호 숨기기' : '암호 표시'}">${icon(showPasswords ? 'EyeOff' : 'Eye')}</button></span></label><label>암호 확인<input id="archive-password-confirm" type="${showPasswords ? 'text' : 'password'}" value="${e(createPasswordConfirm)}" placeholder="같은 암호를 한 번 더 입력" autocomplete="new-password"></label></div><div class="password-info">${isZip ? `<label>ZIP 암호화<select id="zip-crypto"><option value="aes" ${!zipCrypto ? 'selected' : ''}>AES-256 · 권장</option><option value="zipcrypto" ${zipCrypto ? 'selected' : ''}>ZipCrypto · 구형 호환</option></select></label><label>ZIP 압축 방식<select id="zip-compression"><option value="deflate" ${!zipZstd ? 'selected' : ''}>Deflate · 최대 호환</option><option value="zstd" ${zipZstd ? 'selected' : ''}>Zstd · 빠른 압축</option></select></label>` : format === '7z' ? `<label class="option-toggle inline"><input type="checkbox" id="encrypt-header" ${encryptHeader ? 'checked' : ''}> 파일 이름도 암호화</label>` : ''}</div></div>` : ''}
    </details>
    <div class="setting-row">
        <label class="option-toggle"><input type="checkbox" id="trash-after-job" ${trashAfter ? 'checked' : ''}> 압축 검증 후 원본을 휴지통으로 이동</label>
        <button id="compress" class="button primary" ${!sources.length || busy ? 'disabled' : ''}>압축하기</button>
    </div>`;
}
function showAdvancedState() {
    const summary = document.querySelector('#advanced-state');
    if (summary) summary.textContent = [
        (format === 'zip' || format === '7z') && createPassword && '암호 설정됨',
        splitMb && `${splitMb} MiB 분할`,
        format === 'zip' && zipZstd && 'Zstd',
    ].filter(Boolean).join(' · ');
}
function settingsView() {
    return `<section class="preferences">
        ${preferenceControls()}
        <label class="option-toggle"><input id="trash-after" type="checkbox" ${trashAfter ? 'checked' : ''}> 압축 검증 후 원본을 휴지통으로 이동</label>
        <div class="setting-row"><label for="limit">최대 해제 크기</label>
            <input id="limit" type="number" min="1" max="2048" value="${limit}"> GiB <button id="save-limit" class="button">저장</button>
        </div>
        <details><summary>파일 연결</summary>
            <div class="extensions">${extensions.map(ext => `<label><input type="checkbox" name="association" value="${ext}" checked> .${ext}</label>`).join('')}</div>
            <button id="set-default" class="button primary">${os === 'macos' ? '기본 앱으로 설정' : 'Windows 설정에서 연결'}</button>
        </details>
        <div class="setting-row">우클릭 메뉴<button id="shell-settings" class="button">${os === 'macos' ? 'Finder 확장 설정' : '탐색기 확장 등록'}</button></div>
        <div class="setting-row">DalZip ${e(appVersion)}<button id="check-update" class="button">업데이트 확인</button></div>
    </section>`;
}
function renderJob() {
    const box = document.querySelector('#job')!;
    if (updating) { box.innerHTML = ''; return; }
    if (!busy && !outcome && !batchSummary && !loading) { box.innerHTML = ''; return; }
    const pct = progress?.total ? Math.min(100, progress.completed / progress.total * 100) : 0;
    const speed = progress && progress.elapsed > 0 ? progress.completed / progress.elapsed : 0;
    const remaining = progress && progress.total > progress.completed && speed > 0 ? (progress.total - progress.completed) / speed : null;
    const speedLabel = progress?.elapsed ? `${bytes(speed)}/s${remaining !== null ? ` · 남은 시간 ${eta(remaining)}` : ''}` : '준비 중';
    const completed = !!outcome || (!!batchSummary && batchSummary.success > 0);
    const heading = loading ? '압축 파일을 읽고 있습니다' : busy ? jobTitle : batchSummary?.cancelled ? '작업을 취소했습니다' : completed ? '작업을 완료했습니다' : '작업을 완료하지 못했습니다';
    const headingIcon = busy || loading ? icon('LoaderCircle', 'spinning') : completed && !batchSummary?.cancelled && !batchSummary?.failures.length ? icon('Check', 'success') : icon('TriangleAlert', 'failed');
    const result = outcome
        ? `<p class="job-file">${e(outcome.path)}</p><div class="job-bottom"><span>${outcome.files}개 · ${bytes(outcome.bytes)}${outcome.parts > 1 ? ` · ${outcome.parts}개 볼륨` : ''}</span><button id="reveal-result" class="text-button">폴더에서 보기 ${icon('ArrowUpRight')}</button></div>`
        : batchSummary ? '<p class="job-file">성공한 파일이 없습니다.</p>' : '';
    const batch = batchSummary
        ? `<div class="job-batch"><span>성공 ${batchSummary.success}개 · 실패 ${batchSummary.failures.length}개${batchSummary.cancelled ? ` · 취소 ${batchSummary.cancelled}개` : ''}</span>${batchSummary.failures.map(f => `<p class="batch-error">${icon('X')}<b>${e(f.name)}</b><em>${e(f.error)}</em></p>`).join('')}</div>`
        : '';
    const verifyJob = busy && jobTitle === '무결성 검사 중';
    box.innerHTML = `<div class="job-panel glass" role="status" aria-live="polite"><div class="job-heading">${headingIcon}<strong>${heading}</strong>${(outcome || batchSummary) && !busy ? `<button id="dismiss-job" class="icon-button" aria-label="완료 알림 닫기">${icon('X')}</button>` : ''}</div>${busy ? `<div class="progress-track"><span style="width:${pct}%"></span></div><div class="progress-meta"><span>${bytes(progress?.completed || 0)} / ${progress?.total ? bytes(progress.total) : '준비 중'}</span><strong>${pct.toFixed(0)}%</strong></div><p class="job-file">${e(verifyJob ? '체크섬과 데이터를 검사하고 있습니다…' : (progress?.file || '파일을 확인하고 있습니다…'))}</p><div class="job-bottom"><span>${speedLabel}</span>${verifyJob ? '' : '<button id="cancel" class="text-button">작업 취소</button>'}</div>` : `${result}${batch}`}</div>`;
    document.querySelector('#cancel')?.addEventListener('click', async () => { await invoke('cancel_job'); jobTitle = '취소 중 · 미완성 파일 정리'; renderJob(); });
    document.querySelector('#dismiss-job')?.addEventListener('click', () => { outcome = null; batchSummary = null; renderJob(); });
    document.querySelector('#reveal-result')?.addEventListener('click', () => { void invoke('reveal', {path: outcome!.path}).catch(error => notify(String(error), true)); });
    drawIcons();
}
async function loadArchive(path: string, password: string | null = null, encoding = 'auto') {
    if (busy || loading || !ready()) return;
    loading = true; outcome = null; batchSummary = null; renderJob();
    try {
        info = await invoke<Info>('inspect_archive', {path, password, limitGib:limit, encoding});
        listing = new ArchiveList(info.entries);
        archivePassword = password; archiveEncoding = encoding; selectedEntries.clear(); verifyReport = null;
        query = ''; offset = 0; page = 'archive'; remember(path);
    }
    catch (error) {
        loading = false; renderJob();
        const message = String(error);
        if (message.includes('PASSWORD_REQUIRED') || message.includes('PASSWORD_INCORRECT')) {
            const value = await requestPassword(message.includes('PASSWORD_INCORRECT'));
            if (value !== null) await loadArchive(path, value, encoding);
            return;
        }
        notify(`압축 파일을 열 수 없습니다: ${message}`, true); return;
    }
    loading = false; render();
}
async function chooseArchive() { if (busy || loading || !ready()) return; try { const path = await open({ multiple: false, filters: [{name:'압축 파일', extensions: archiveFilters}] }); if (typeof path === 'string') await loadArchive(path); } catch (error) { notify(String(error), true); } }
async function addSources(directory: boolean) {
    if (busy || !ready()) return;
    try { const paths = await open({ multiple: true, directory }); if (paths) { sources = [...new Set([...sources, ...(Array.isArray(paths) ? paths : [paths])])]; page = 'create'; render(); } } catch (error) { notify(String(error), true); }
}
async function runJob(title: string, commandName: string, args: Record<string, unknown>): Promise<Outcome | null> {
    if (busy) return null;
    busy = true; jobTitle = title; progress = null; outcome = null; batchSummary = null; render();
    try { outcome = await invoke<Outcome>(commandName, args); if (commandName === 'create_archive') { remember(outcome.path); const request = args.args as { trashAfter?: boolean }; if (request.trashAfter && !outcome.warning) sources = []; } }
    catch (error) { busy = false; render(); throw error; }
    busy = false; render();
    if (outcome?.warning) notify(outcome.warning, true);
    if (commandName === 'extract_archive' && preferences.mainOpenFolder && outcome && args.openResult !== false) await invoke('open_folder', {path:outcome.path}).catch(error => notify(String(error), true));
    return outcome;
}
async function extract(selectedOnly = false) {
    if (!info || busy || loading || !ready()) return;
    const selection = selectedOnly ? [...selectedEntries].sort((a, b) => a - b) : undefined;
    if (selectedOnly && !selection?.length) { notify('압축을 풀 항목을 먼저 선택하세요.', true); return; }
    let password: string | null = archivePassword;
    if (password === null && info.entries.some(v => v.encrypted)) { password = await requestPassword(); if (password === null) return; }
    let destination: string;
    try {
        const selected = await open({
            directory: true, multiple: false, title: '압축을 해제할 상위 폴더 선택',
            defaultPath: localStorage.getItem(lastDestinationKey) || undefined,
        });
        if (typeof selected !== 'string') return;
        destination = selected;
    } catch (error) { notify(String(error), true); return; }
    const title = selectedOnly ? `선택한 ${selection!.length}개 항목 압축 해제 중` : '안전하게 압축 해제 중';
    for (;;) {
        try {
            const result = await runJob(title, 'extract_archive', {path:info.path, destination, password, limitGib:limit, encoding: archiveEncoding, selection});
            if (result) {
                if (selectedOnly) { selectedEntries.clear(); render(); }
                try { localStorage.setItem(lastDestinationKey, destination); }
                catch { notify('최근 해제 폴더를 저장하지 못했습니다.', true); }
            }
            return;
        } catch (error) {
            const message = String(error);
            if (message.includes('PASSWORD_REQUIRED') || message.includes('PASSWORD_INCORRECT')) {
                const value = await requestPassword(message.includes('PASSWORD_INCORRECT'));
                if (value === null) return;
                password = value; archivePassword = value;
                continue;
            }
            notify(message, true); return;
        }
    }
}
async function verifyArchive() {
    if (!info || busy || !ready()) return;
    let password: string | null = archivePassword;
    if (password === null && info.entries.some(v => v.encrypted)) { password = await requestPassword(); if (password === null) return; }
    for (;;) {
        busy = true; jobTitle = '무결성 검사 중'; progress = null; outcome = null; batchSummary = null; verifyReport = null; render();
        try {
            verifyReport = await invoke<VerifyReport>('verify_archive', {path: info.path, password, limitGib: limit, encoding: archiveEncoding});
            break;
        } catch (error) {
            busy = false; render();
            const message = String(error);
            if (message.includes('PASSWORD_REQUIRED') || message.includes('PASSWORD_INCORRECT')) {
                const value = await requestPassword(message.includes('PASSWORD_INCORRECT'));
                if (value === null) return;
                password = value; archivePassword = value;
                continue;
            }
            notify(`무결성 검사 실패: ${message}`, true); return;
        }
    }
    busy = false; progress = null; render();
    if (verifyReport?.ok) notify(`${verifyReport.checkedFiles.toLocaleString()}개 파일 · ${bytes(verifyReport.checkedBytes)} 검사 완료 · 정상`);
    else notify(`무결성 문제 ${verifyReport?.issues.length || 0}건을 발견했습니다.`, true);
}
async function runCompress(targets: string[], targetFormat: string, password: string | null = null, options: { zipCrypto?: boolean; zipZstd?: boolean; encryptHeader?: boolean; splitSize?: number | null } = {}): Promise<boolean> {
    try {
        const suggested = await invoke<string>('suggest_output', { sources: targets, format: targetFormat });
        const extension = targetFormat.split('.').pop()!;
        const output = await save({title:'새 압축 파일 저장', defaultPath:suggested, filters:[{name:targetFormat.toUpperCase()+' 압축 파일', extensions:[extension]}]});
        if (!output) return false;
        await runJob('파일을 하나로 압축 중', 'create_archive', { args: { sources: targets, output, level, format: targetFormat, trashAfter, password, zipCrypto: options.zipCrypto ?? false, zipZstd: options.zipZstd ?? false, encryptHeader: options.encryptHeader ?? false, splitSize: options.splitSize ?? null } });
        return true;
    } catch (error) { notify(String(error), true); return false; }
}
async function compress() {
    if (!sources.length || busy || !ready()) return;
    const supportsPassword = format === 'zip' || format === '7z';
    const password = supportsPassword ? (createPassword || null) : null;
    if (password && createPassword !== createPasswordConfirm) {
        const details = document.querySelector<HTMLDetailsElement>('#advanced');
        if (details) details.open = true;
        notify('두 암호가 일치하지 않습니다.', true); return;
    }
    const options = { zipCrypto: format === 'zip' && zipCrypto, zipZstd: format === 'zip' && zipZstd, encryptHeader: format === '7z' && encryptHeader, splitSize: splitMb ? splitMb * 1024 * 1024 : null };
    if (await runCompress(sources, format, password, options)) {
        createPassword = ''; createPasswordConfirm = ''; showPasswords = false; zipCrypto = false; zipZstd = false; encryptHeader = false; splitMb = 0; render();
    }
}
function bind() {
    const advanced = document.querySelector<HTMLDetailsElement>('#advanced');
    if (advanced) {
        advanced.oninput = showAdvancedState;
        showAdvancedState();
    }
    document.querySelector('#check-update')?.addEventListener('click', () => { if (ready()) void checkForUpdates?.(true); });
    document.querySelectorAll<HTMLElement>('[data-window]').forEach(control => control.addEventListener('click', () => {
        if (!native) return;
        const action = control.dataset.window;
        if (action === 'minimize') void appWindow.minimize().catch(() => {});
        else if (action === 'maximize') { void appWindow.toggleMaximize().then(syncWindowState).catch(() => {}); }
        else if (action === 'close') void appWindow.close().catch(() => {});
    }));
    document.querySelector('.titlebar')?.addEventListener('dblclick', event => {
        if (!native || (event.target as HTMLElement).closest('button')) return;
        void appWindow.toggleMaximize().then(syncWindowState).catch(() => {});
    });
    document.querySelectorAll<HTMLElement>('[data-page]').forEach(el => el.addEventListener('click', () => { page = el.dataset.page as typeof page; render(); }));
    for (const id of ['quick-open','open-main','empty-open']) document.getElementById(id)?.addEventListener('click', () => { void chooseArchive(); });
    document.querySelectorAll<HTMLElement>('[data-recent]').forEach(el => el.addEventListener('click', () => { void loadArchive(recent[Number(el.dataset.recent)].path); }));
    document.querySelector('#clear-recent')?.addEventListener('click', () => {
        recent = []; localStorage.removeItem('dalzip-recent'); localStorage.removeItem(lastDestinationKey); render();
    });
    document.querySelector('#add-files')?.addEventListener('click', () => { void addSources(false); });
    document.querySelector('#add-folder')?.addEventListener('click', () => { void addSources(true); });
    document.querySelectorAll<HTMLElement>('[data-remove]').forEach(el => el.addEventListener('click', () => { if (busy) return; sources.splice(Number(el.dataset.remove), 1); render(); }));
    document.querySelector('#level')?.addEventListener('change', ev => { level = Number((ev.target as HTMLSelectElement).value); });
    document.querySelector('#archive-password')?.addEventListener('input', ev => { createPassword = (ev.target as HTMLInputElement).value; });
    document.querySelector('#archive-password-confirm')?.addEventListener('input', ev => { createPasswordConfirm = (ev.target as HTMLInputElement).value; });
    document.querySelector('#toggle-passwords')?.addEventListener('click', () => { showPasswords = !showPasswords; render(); });
    document.querySelector('#zip-crypto')?.addEventListener('change', ev => { zipCrypto = (ev.target as HTMLSelectElement).value === 'zipcrypto'; });
    document.querySelector('#zip-compression')?.addEventListener('change', ev => { zipZstd = (ev.target as HTMLSelectElement).value === 'zstd'; showAdvancedState(); });
    document.querySelector('#split-size')?.addEventListener('change', ev => { splitMb = Number((ev.target as HTMLSelectElement).value) || 0; showAdvancedState(); });
    document.querySelector('#encrypt-header')?.addEventListener('change', ev => { encryptHeader = (ev.target as HTMLInputElement).checked; });
    document.querySelector('#compress')?.addEventListener('click', () => { void compress(); });
    document.querySelector('#extract')?.addEventListener('click', () => { void extract(false); });
    document.querySelector('#extract-selected')?.addEventListener('click', () => { void extract(true); });
    document.querySelector('#verify-archive')?.addEventListener('click', () => { void verifyArchive(); });
    document.querySelector('#encoding')?.addEventListener('change', ev => { if (!info) return; archiveEncoding = (ev.target as HTMLSelectElement).value; void loadArchive(info.path, archivePassword, archiveEncoding); });
    document.querySelector('#entries')?.addEventListener('change', ev => { const target = ev.target as HTMLInputElement; if (target.dataset.select !== undefined) selectEntry(Number(target.dataset.select), target.checked); });
    document.querySelector('#select-filtered')?.addEventListener('change', ev => { selectFiltered((ev.target as HTMLInputElement).checked); });
    document.querySelectorAll<HTMLElement>('[data-sort]').forEach(button => button.addEventListener('click', () => {
        listing.sortBy(button.dataset.sort as SortKey);
        showEntryPage(0);
    }));
    document.querySelector('#search')?.addEventListener('input', ev => { query = (ev.target as HTMLInputElement).value; offset = 0; renderEntries(); });
    document.querySelector('#previous')?.addEventListener('click', () => showEntryPage(offset - pageSize));
    document.querySelector('#next')?.addEventListener('click', () => showEntryPage(offset + pageSize));
    document.querySelector('#set-default')?.addEventListener('click', async () => { if (!ready()) return; try { notify(await invoke<string>('set_default', {extensions:Array.from(document.querySelectorAll<HTMLInputElement>('input[name=association]:checked')).map(v => v.value)})); } catch (error) { notify(String(error), true); } });
    document.querySelector('#save-limit')?.addEventListener('click', () => { const value = Number((document.querySelector('#limit') as HTMLInputElement).value); if (!Number.isInteger(value) || value < 1 || value > 2048) { notify('1~2048 사이의 정수를 입력하세요.', true); return; } limit = value; localStorage.setItem('dalzip-limit', String(limit)); notify('해제 크기 한도를 저장했습니다.'); });
    document.querySelector('#format')?.addEventListener('change', ev => { format = (ev.target as HTMLSelectElement).value; render(); });
    for (const id of ['trash-after','trash-after-job']) document.getElementById(id)?.addEventListener('change', ev => { trashAfter = (ev.target as HTMLInputElement).checked; localStorage.setItem('dalzip-trash-after', String(trashAfter)); });
    document.querySelector('#shell-settings')?.addEventListener('click', async () => { if (!ready()) return; try { notify(await invoke<string>('shell_settings')); } catch (error) { notify(String(error), true); } });
    renderEntries();
}
async function extractFiles(paths: string[], layout: 'here' | 'named') {
    if (!ready()) return;
    const summary: BatchSummary = { success: 0, failures: [], cancelled: 0 };
    let lastSuccess: Outcome | null = null;
    let cancelled = false;
    for (const path of paths) {
        let password: string | null = null;
        for (;;) {
            try {
                const title = layout === 'here' ? '현재 폴더에 압축 풀기' : `${stem(name(path))} 압축 풀기`;
                const result = await runJob(title, 'extract_archive', { path, password, limitGib: limit, layout, openResult: false });
                if (result) { summary.success += 1; lastSuccess = result; }
                else cancelled = true;
                break;
            } catch (error) {
                const message = String(error);
                if (message.includes('PASSWORD_REQUIRED') || message.includes('PASSWORD_INCORRECT')) {
                    const value = await requestPassword(message.includes('PASSWORD_INCORRECT'));
                    if (value === null) { cancelled = true; break; }
                    password = value;
                    continue;
                }
                if (message.includes('작업을 취소했습니다')) cancelled = true;
                else summary.failures.push({ name: name(path), error: message });
                if (paths.length === 1) notify(message, true);
                break;
            }
        }
        if (cancelled) break;
    }
    if (paths.length > 1) {
        summary.cancelled = paths.length - summary.success - summary.failures.length;
        outcome = lastSuccess;
        batchSummary = summary;
        renderJob();
    }
    if (preferences.mainOpenFolder && lastSuccess) await invoke('open_folder', { path: lastSuccess.path }).catch(error => notify(String(error), true));
}
async function handlePaths(paths: string[], action: ShellAction = 'open') {
    if (!paths.length) return;
    if (busy || loading) { notify('진행 중인 작업을 마친 뒤 파일을 다시 열어주세요.'); return; }
    if (action === 'extract-here' || action === 'extract-named') {
        await extractFiles(paths, action === 'extract-here' ? 'here' : 'named');
        return;
    }
    if (action === 'compress' || action === 'compress-options') {
        sources = [...new Set(paths)]; format = 'zip'; page = 'create'; render();
        return;
    }
    if (paths.length === 1 && archiveLike(paths[0])) await loadArchive(paths[0]);
    else { sources = [...new Set(paths)]; page = 'create'; render(); }
}
async function receivePending() { const requests = await invoke<{paths:string[];action:string}[]>('pending_files'); for (const request of requests) await handlePaths(request.paths, request.action as ShellAction); }
document.addEventListener('keydown', ev => { if (!(ev.metaKey || ev.ctrlKey)) return; if (ev.key.toLowerCase() === 'o') { ev.preventDefault(); void chooseArchive(); } else if (ev.key.toLowerCase() === 'n') { ev.preventDefault(); page = 'create'; render(); } });
render();
const preferencesReady = initializePreferences(() => {}, message => notify(message, true));
if (native) {
    void (async () => {
        await preferencesReady;
        os = await invoke<string>('platform');
        appVersion = await getVersion();
        void appWindow.onResized(() => { void syncWindowState(); });
        await syncWindowState();
        checkForUpdates = initializeUpdater({isBusy: () => busy || loading, setInstalling: value => { updating = value; busy = value; render(); }, notify});
        await listen<string>('job-phase', ev => { jobTitle = ev.payload; progress = null; renderJob(); });
        await listen<Progress>('progress', ev => { progress = ev.payload; renderJob(); });
        await listen('exit-blocked', () => notify('작업을 취소하거나 완료한 뒤 앱을 종료해주세요.'));
        await listen('open-files', async () => { await receivePending(); });
        await getCurrentWebview().onDragDropEvent(({ payload }) => {
            const blocked = busy || loading || updating || !!document.querySelector('dialog[open]');
            const action = archiveDrop(payload, blocked);
            if (payload.type !== 'drop') return;
            if (action) void handlePaths(payload.paths, action);
            else notify('진행 중인 작업을 마친 뒤 다시 놓아주세요.');
        });
        render(); await receivePending();
        void checkForUpdates();
        setInterval(() => { void checkForUpdates?.(); }, 6 * 60 * 60 * 1000);
    })().catch(error => notify(`앱 초기화 오류: ${String(error)}`, true));
}
