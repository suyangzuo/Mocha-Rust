param(
    [int]$DurationSec = 0,
    [int]$FrontendPort = 41738
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -AssemblyName System.Net.Http

$Root = $PSScriptRoot
$UiDir = Join-Path $Root 'ui'
$PaperPath = Join-Path $Root '测试试卷.md'
if (-not (Test-Path $PaperPath)) { throw "找不到试卷文件：$PaperPath" }
if (-not (Test-Path $UiDir)) { throw "找不到前端目录：$UiDir" }

$existingListener = Get-NetTCPConnection -LocalPort 41731 -State Listen -ErrorAction SilentlyContinue
if ($existingListener) { throw '端口 41731 已被占用，请先关闭正在运行的服务端再执行本脚本。' }

$nodeCmd = Get-Command node -ErrorAction SilentlyContinue
if (-not $nodeCmd) { throw '未找到 Node.js（node 命令），前端实时服务器需要 Node.js。' }
$NodeExe = $nodeCmd.Source

$pythonCmd = Get-Command python -ErrorAction SilentlyContinue
if (-not $pythonCmd) { throw '未找到 Python（python 命令），生成模拟答卷 SQLite 数据库需要 Python。' }
$PythonExe = $pythonCmd.Source

$Automation = [System.Windows.Automation.AutomationElement]
$script:AutomationIdProp = [System.Windows.Automation.AutomationElement]::AutomationIdProperty

function Find-ByAutomationId($Root, [string]$Id) {
    $cond = New-Object System.Windows.Automation.PropertyCondition($script:AutomationIdProp, $Id)
    return $Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
}

function Get-WindowRootByPid([int]$PidValue) {
    $gp = Get-Process -Id $PidValue -ErrorAction SilentlyContinue
    if (-not $gp -or $gp.MainWindowHandle -eq [IntPtr]::Zero) { return $null }
    return $Automation::FromHandle($gp.MainWindowHandle)
}

function Invoke-ButtonById($Root, [string]$Id) {
    $el = Find-ByAutomationId $Root $Id
    if (-not $el) { return $false }
    $pattern = $el.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
    if (-not $pattern) { return $false }
    $pattern.Invoke()
    return $true
}

function Set-EditById($Root, [string]$Id, [string]$Value) {
    $el = Find-ByAutomationId $Root $Id
    if (-not $el) { return $false }
    $pattern = $el.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
    if (-not $pattern) { return $false }
    $pattern.SetValue($Value)
    return $true
}

function Start-TestApp([string]$ExePath, [string]$AppDataDir) {
    New-Item -ItemType Directory -Force $AppDataDir | Out-Null
    $env:MOCHA_APPDATA_DIR = $AppDataDir
    try {
        $p = Start-Process -FilePath $ExePath -WorkingDirectory (Split-Path $ExePath) -PassThru
    } finally {
        Remove-Item Env:MOCHA_APPDATA_DIR -ErrorAction SilentlyContinue
    }
    return $p
}

function Stop-ProcessTreeByRootId([int]$RootPid) {
    if ($RootPid -le 0) { return }
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $RootPid" -ErrorAction SilentlyContinue)
    foreach ($child in $children) {
        Stop-ProcessTreeByRootId ([int]$child.ProcessId)
    }
    Stop-Process -Id $RootPid -Force -ErrorAction SilentlyContinue
}

function Invoke-ServerApi([string]$Method, [string]$Path, $BodyObj) {
    $uri = "http://127.0.0.1:41731$Path"
    if ($null -ne $BodyObj) {
        $json = $BodyObj | ConvertTo-Json -Depth 20 -Compress
        $bodyBytes = [Text.Encoding]::UTF8.GetBytes($json)
        return Invoke-RestMethod -Method $Method -Uri $uri -Body $bodyBytes -ContentType 'application/json; charset=utf-8' -TimeoutSec 5
    }
    return Invoke-RestMethod -Method $Method -Uri $uri -TimeoutSec 5
}

function Get-FreeTcpPort() {
    $listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $p = $listener.LocalEndpoint.Port
    $listener.Stop()
    return $p
}

$work = Join-Path $env:TEMP ("mocha-test-sim-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
$globalStateFile = Join-Path $env:TEMP '.exam-state.json'
$stateBackup = Join-Path $work 'exam-state.backup.json'
$hadGlobalState = Test-Path $globalStateFile
$originalPathEnv = $env:PATH
$originalTauriConfig = $env:TAURI_CONFIG

$serverProc = $null
$clientProc = $null
$devServerProc = $null
$serverInnerPid = 0
$clientInnerPid = 0
$httpClient = $null
$serverResultsDir = $null
$resultsRootExisted = $false
$preExistingResultFiles = $null
$script:stopRequested = $false
$cancelHandler = $null

try {
    New-Item -ItemType Directory -Force $work | Out-Null

    $portInUse = [bool](Get-NetTCPConnection -LocalPort $FrontendPort -State Listen -ErrorAction SilentlyContinue)
    if ($portInUse) {
        Write-Host "前端端口 $FrontendPort 已被占用，自动改用随机空闲端口（会触发一次带新端口配置的编译）。" -ForegroundColor Yellow
        $FrontendPort = Get-FreeTcpPort
    }

    $nodeServerScript = Join-Path $work 'ui-dev-server.cjs'
    $nodeSource = @'
const http = require('http');
const fs = require('fs');
const path = require('path');

const uiDir = path.resolve(process.argv[2]);
const port = parseInt(process.argv[3], 10);
const sseClients = new Set();
let debounceTimer = null;

const liveReloadJs = `(() => {
  const es = new EventSource('/__sse');
  es.onmessage = () => location.reload();
})();\n`;

const mimeTypes = {
  '.html': 'text/html; charset=utf-8',
  '.htm': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.ico': 'image/x-icon',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.gif': 'image/gif',
  '.webp': 'image/webp',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.ttf': 'font/ttf'
};

function notifyReload() {
  for (const res of sseClients) {
    try { res.write('data: reload\n\n'); } catch (_) {}
  }
}

try {
  fs.watch(uiDir, { recursive: true }, () => {
    if (debounceTimer) clearTimeout(debounceTimer);
    debounceTimer = setTimeout(notifyReload, 200);
  });
} catch (e) {
  setInterval(() => {}, 1000);
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://127.0.0.1');
  const pathname = decodeURIComponent(url.pathname);

  if (pathname === '/__dev_server_ping') {
    res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8', 'Access-Control-Allow-Origin': '*' });
    res.end(JSON.stringify({ mochaUiDev: true }));
    return;
  }

  if (pathname === '/__live_reload.js') {
    res.writeHead(200, { 'Content-Type': 'text/javascript; charset=utf-8', 'Cache-Control': 'no-store' });
    res.end(liveReloadJs);
    return;
  }

  if (pathname === '/__sse') {
    res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache', 'Connection': 'keep-alive', 'Access-Control-Allow-Origin': '*' });
    res.write(': connected\n\n');
    sseClients.add(res);
    req.on('close', () => sseClients.delete(res));
    return;
  }

  const filePath = path.resolve(uiDir, '.' + pathname);
  if (filePath !== uiDir && !filePath.startsWith(uiDir + path.sep)) {
    res.writeHead(403);
    res.end('Forbidden');
    return;
  }

  fs.stat(filePath, (err, stat) => {
    if (err || !stat.isFile()) {
      res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end('Not Found: ' + pathname);
      return;
    }
    fs.readFile(filePath, (readErr, data) => {
      if (readErr) {
        res.writeHead(500);
        res.end('Internal Error');
        return;
      }
      const ext = path.extname(filePath).toLowerCase();
      const headers = { 'Content-Type': mimeTypes[ext] || 'application/octet-stream', 'Cache-Control': 'no-store' };
      res.writeHead(200, headers);
      if (ext === '.html' || ext === '.htm') {
        let html = data.toString('utf8');
        if (!html.includes('/__live_reload.js')) {
          html = html.includes('</body>') ? html.replace('</body>', '<script src="/__live_reload.js"></script></body>') : html + '<script src="/__live_reload.js"></script>';
        }
        res.end(html, 'utf8');
      } else {
        res.end(data);
      }
    });
  });
});

server.listen(port, '127.0.0.1', () => {
  console.log('ui dev server listening on ' + port);
});
'@
    [System.IO.File]::WriteAllText($nodeServerScript, $nodeSource, (New-Object System.Text.UTF8Encoding($false)))

    Write-Host "正在启动本地前端实时服务器（直接读取 $UiDir，端口 $FrontendPort）..." -ForegroundColor Cyan
    $devServerProc = Start-Process -FilePath $NodeExe -ArgumentList @("`"$nodeServerScript`"", "`"$UiDir`"", "`"$FrontendPort`"") -WorkingDirectory $Root -WindowStyle Hidden -PassThru

    $swPing = [Diagnostics.Stopwatch]::StartNew()
    $pingOk = $false
    while ($swPing.Elapsed.TotalSeconds -lt 15 -and -not $pingOk) {
        if ($devServerProc.HasExited) { throw '前端实时服务器启动失败。' }
        try {
            $ping = Invoke-RestMethod -Uri "http://127.0.0.1:$FrontendPort/__dev_server_ping" -TimeoutSec 2
            if ($ping.mochaUiDev) { $pingOk = $true }
        } catch { Start-Sleep -Milliseconds 200 }
    }
    if (-not $pingOk) { throw '前端实时服务器未响应。' }

    $MingwBin = if ($env:MINGW_BIN) { $env:MINGW_BIN } else { 'C:\msys64\mingw64\bin' }
    $WrapperDir = Join-Path $Root 'scripts\winres-bin'
    $env:PATH = "$WrapperDir;$MingwBin;$env:PATH"
    $env:TAURI_CONFIG = (@{ build = @{ devUrl = "http://127.0.0.1:$FrontendPort" } } | ConvertTo-Json -Compress)

    Write-Host "正在编译启用实时前端加载的服务端和客户端（首次切换模式需编译一次，之后未改代码时命中缓存很快）..." -ForegroundColor Cyan
    Push-Location $Root
    try {
        cargo build --release -p mocha-server -p mocha-client
        if ($LASTEXITCODE -ne 0) { throw "内层程序编译失败（exit code $LASTEXITCODE）" }
    } finally {
        Pop-Location
        $env:PATH = $originalPathEnv
        if ($null -ne $originalTauriConfig) { $env:TAURI_CONFIG = $originalTauriConfig } else { Remove-Item Env:TAURI_CONFIG -ErrorAction SilentlyContinue }
    }

    $ServerExe = Join-Path $Root 'target\x86_64-pc-windows-gnu\release\mocha-server.exe'
    $ClientExe = Join-Path $Root 'target\x86_64-pc-windows-gnu\release\mocha-client.exe'
    if (-not (Test-Path $ServerExe)) { throw "编译产物不存在：$ServerExe" }
    if (-not (Test-Path $ClientExe)) { throw "编译产物不存在：$ClientExe" }

    if ($hadGlobalState) {
        Copy-Item $globalStateFile $stateBackup -Force
        Remove-Item $globalStateFile -Force
    }

    $studentCount = Get-Random -Minimum 25 -Maximum 76
    $classCount = Get-Random -Minimum 1 -Maximum 4
    $classPool = @('2401', '2402', '2403', '2501', '2502', '2503') | Sort-Object { Get-Random }
    $classes = @($classPool[0..($classCount - 1)])

    $surnames = @('张', '王', '李', '赵', '刘', '陈', '杨', '黄', '周', '吴', '徐', '孙', '胡', '朱', '高', '林', '何', '郭', '马', '罗', '梁', '宋', '郑', '谢', '韩', '唐', '冯', '于', '董', '萧')
    $givenChars = @('伟', '芳', '娜', '敏', '静', '丽', '强', '磊', '军', '洋', '勇', '艳', '杰', '娟', '涛', '明', '超', '霞', '平', '刚', '桂', '文', '辉', '力', '成', '华', '健', '俊', '帆', '悦', '宁', '晨', '宇', '轩', '涵', '熙')

    $classAssignments = New-Object System.Collections.ArrayList
    foreach ($cid in $classes) { [void]$classAssignments.Add($cid) }
    for ($i = $classCount; $i -lt $studentCount; $i++) {
        [void]$classAssignments.Add(($classes | Get-Random))
    }
    if ($classCount -gt 1) {
        $firstClassCount = @($classAssignments | Where-Object { $_ -eq $classes[0] }).Count
        $hasUnequal = @($classAssignments | Group-Object | Where-Object { $_.Count -ne $firstClassCount }).Count -gt 0
        if (-not $hasUnequal) {
            $classAssignments[$classAssignments.IndexOf($classes[0])] = $classes[1]
        }
    }
    $classAssignments = @($classAssignments | Sort-Object { Get-Random })

    $usedNames = @{}
    $perClassNum = @{}
    $students = New-Object System.Collections.ArrayList
    for ($i = 0; $i -lt $studentCount; $i++) {
        $cid = $classAssignments[$i]
        if (-not $perClassNum.ContainsKey($cid)) { $perClassNum[$cid] = 0 }
        $perClassNum[$cid] += 1
        $sid = '{0:D2}' -f $perClassNum[$cid]

        do {
            $targetLen = Get-Random -Minimum 2 -Maximum 5
            $given = ''
            for ($g = 0; $g -lt ($targetLen - 1); $g++) { $given += ($givenChars | Get-Random) }
            $name = ($surnames | Get-Random) + $given
        } while ($usedNames.ContainsKey($name))
        $usedNames[$name] = $true

        [void]$students.Add([pscustomobject]@{
            clientId  = [Guid]::NewGuid().ToString('N')
            classId   = $cid
            name      = $name
            studentId = $sid
        })
    }

    $manualStudent = $students[$students.Count - 1]
    $simStudents = @($students[0..($students.Count - 2)])

    $serverData = Join-Path $work 'server-appdata'
    $savedPaperDir = Join-Path $serverData 'LanExamServer'
    New-Item -ItemType Directory -Force $savedPaperDir | Out-Null
    Copy-Item $PaperPath (Join-Path $savedPaperDir 'current-paper.md') -Force
    $initialState = @{ version = 1; examId = [Guid]::NewGuid().ToString(); paperFileName = (Split-Path $PaperPath -Leaf); clients = @() } | ConvertTo-Json -Depth 5 -Compress
    [System.IO.File]::WriteAllText($globalStateFile, $initialState, (New-Object System.Text.UTF8Encoding($false)))

    Write-Host ("正在启动服务端（考试人数 {0} 人，共 {1} 个班级：{2}）..." -f $studentCount, $classCount, ($classes -join '、'))
    $serverProc = Start-TestApp $ServerExe $serverData
    $serverInnerPid = $serverProc.Id

    $sw = [Diagnostics.Stopwatch]::StartNew()
    $restoreInvoked = $false
    while ($sw.Elapsed.TotalSeconds -lt 30 -and -not $restoreInvoked) {
        $serverRoot = Get-WindowRootByPid $serverInnerPid
        if ($serverRoot) { $restoreInvoked = Invoke-ButtonById $serverRoot 'restore-previous-exam' }
        if (-not $restoreInvoked) { Start-Sleep -Milliseconds 300 }
    }
    if (-not $restoreInvoked) { throw '未找到服务端的“恢复上次考试”按钮，无法自动载入试卷。' }

    $paper = $null
    for ($t = 0; $t -lt 60; $t++) {
        try {
            $paper = Invoke-ServerApi 'GET' '/api/paper' $null
            if ($paper -and $paper.examId -and $paper.sections) { break }
        } catch { }
        $paper = $null
        Start-Sleep -Milliseconds 300
    }
    if (-not $paper) { throw '服务端自动载入 测试试卷.md 失败。' }
    $examId = [string]$paper.examId
    Write-Host "试卷已自动载入：$($paper.paperName)（examId: $examId）"

    $sectionTotals = @{}
    foreach ($s in $paper.sections) { $sectionTotals[$s.key] = @($s.questions).Count }

    Write-Host "正在登录 $($simStudents.Count) 名模拟考生（预留 1 人供真实客户端预填）..."
    $loggedIn = New-Object System.Collections.ArrayList
    foreach ($stu in $simStudents) {
        $progress = @{}
        foreach ($key in $sectionTotals.Keys) {
            $totalQ = [int]$sectionTotals[$key]
            $progress[$key] = @{ answered = (Get-Random -Minimum 0 -Maximum ($totalQ + 1)); total = $totalQ }
        }
        $body = @{
            clientId = $stu.clientId
            lanIp = '127.0.0.1'
            examId = $examId
            confirmDuplicate = $true
            progress = $progress
            student = @{ classId = $stu.classId; name = $stu.name; studentId = $stu.studentId }
        }
        try {
            $resp = Invoke-ServerApi 'POST' '/api/login' $body
            if ($resp.ok) {
                [void]$loggedIn.Add([pscustomobject]@{
                    clientId = $stu.clientId
                    student = $resp.student
                    progress = $progress
                    submitted = $false
                })
            }
        } catch {
            Write-Warning "模拟考生 $($stu.classId)/$($stu.name)/$($stu.studentId) 登录失败：$($_.Exception.Message)"
        }
    }

    $dashboardBefore = Invoke-ServerApi 'GET' '/api/dashboard' $null
    $serverResultsDir = [string]$dashboardBefore.resultsDir
    $resultsRootExisted = [bool]($serverResultsDir -and (Test-Path $serverResultsDir))
    $preExistingResultFiles = New-Object 'System.Collections.Generic.HashSet[string]'
    if ($resultsRootExisted) {
        Get-ChildItem -Path $serverResultsDir -File -Recurse -Force -ErrorAction SilentlyContinue | ForEach-Object { [void]$preExistingResultFiles.Add($_.FullName) }
    }

    $submitTasks = New-Object System.Collections.ArrayList
    foreach ($cid in $classes) {
        $classItems = @($loggedIn | Where-Object { $_.student.classId -eq $cid })
        if ($classItems.Count -eq 0) { continue }
        $submitNum = Get-Random -Minimum 1 -Maximum ($classItems.Count + 1)
        $chosen = @($classItems | Sort-Object { Get-Random } | Select-Object -First $submitNum)
        foreach ($item in $chosen) {
            $candidateId = [string]$item.student.candidateId
            if (-not $candidateId) { $candidateId = $item.clientId }
            [void]$submitTasks.Add([pscustomobject]@{
                item = $item
                clientId = $item.clientId
                candidateId = $candidateId
                classId = $item.student.classId
                name = $item.student.name
                studentId = $item.student.studentId
            })
        }
    }

    Write-Host ("正在为 {0} 名随机抽中的考生生成 SQLite 答卷并上传服务端进行真实评分..." -f $submitTasks.Count) -ForegroundColor Cyan
    $allQuestionsSpec = @()
    foreach ($s in $paper.sections) {
        foreach ($q in $s.questions) {
            $allQuestionsSpec += [pscustomobject]@{
                id = $q.id
                type = $q.type
                number = $q.number
                text = $q.text
                score = $q.score
                optionKeys = @($q.options | ForEach-Object { $_.key })
            }
        }
    }

    $pyScriptPath = Join-Path $work 'make_and_upload.py'
    $pySource = @'
import datetime
import json
import os
import random
import sqlite3
import sys
import urllib.error
import urllib.request

with open(sys.argv[1], 'r', encoding='utf-8') as f:
    spec = json.load(f)

questions = spec['questions']
exam_id = spec['examId']
total_score = float(spec['totalScore'])
total_score_str = str(int(total_score) if total_score.is_integer() else total_score)
submitted_at = datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%S.%f')[:23] + 'Z'

schema = """
PRAGMA journal_mode = DELETE;
CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE answers (
  question_id TEXT PRIMARY KEY,
  question_type TEXT NOT NULL,
  question_number INTEGER NOT NULL,
  question_text TEXT NOT NULL,
  answer_json TEXT NOT NULL,
  earned_score REAL,
  maximum_score REAL NOT NULL
);
CREATE TABLE summary (
  candidate_id TEXT PRIMARY KEY,
  exam_id TEXT NOT NULL,
  class_id TEXT NOT NULL,
  student_name TEXT NOT NULL,
  student_id TEXT NOT NULL,
  ip_address TEXT NOT NULL DEFAULT '',
  submitted_at TEXT NOT NULL,
  raw_score REAL,
  final_score INTEGER,
  total_score REAL NOT NULL
);
"""

def make_answer(q):
    t = q['type']
    keys = q.get('optionKeys') or []
    if t == 'single':
        return random.choice(keys) if keys else 'A'
    if t == 'judge':
        return random.choice(['对', '错'])
    if t == 'multiple':
        if not keys:
            return ['A']
        n = random.randint(1, len(keys))
        return sorted(random.sample(keys, n))
    if t == 'blank':
        return ['模拟作答']
    return '模拟论述作答内容'

work_dir = os.path.join(spec['workDir'], 'sub_dbs')
os.makedirs(work_dir, exist_ok=True)
uploaded = []
errors = []

for idx, t in enumerate(spec['tasks']):
    db_path = os.path.join(work_dir, 'sub_%d.sqlite3' % idx)
    if os.path.exists(db_path):
        os.remove(db_path)
    conn = sqlite3.connect(db_path)
    try:
        conn.executescript(schema)
        meta = [
            ('format_version', '2'),
            ('candidate_id', t['candidateId']),
            ('exam_id', exam_id),
            ('class_id', t['classId']),
            ('student_name', t['name']),
            ('student_id', t['studentId']),
            ('ip_address', '127.0.0.1'),
            ('submitted_at', submitted_at),
            ('total_score', total_score_str),
        ]
        conn.executemany('INSERT INTO metadata (key, value) VALUES (?, ?)', meta)
        for q in questions:
            aj = json.dumps(make_answer(q), ensure_ascii=False)
            conn.execute(
                'INSERT INTO answers (question_id, question_type, question_number, question_text, answer_json, maximum_score) VALUES (?,?,?,?,?,?)',
                (q['id'], q['type'], int(q['number']), q['text'], aj, float(q['score'])),
            )
        conn.execute(
            'INSERT INTO summary (candidate_id, exam_id, class_id, student_name, student_id, ip_address, submitted_at, total_score) VALUES (?,?,?,?,?,?,?,?)',
            (t['candidateId'], exam_id, t['classId'], t['name'], t['studentId'], '127.0.0.1', submitted_at, total_score),
        )
        conn.commit()
    finally:
        conn.close()

    with open(db_path, 'rb') as f:
        body = f.read()
    url = 'http://127.0.0.1:41731/api/results/' + t['classId']
    req = urllib.request.Request(url, data=body, method='PUT', headers={
        'Content-Type': 'application/octet-stream',
        'X-Exam-Client': t['clientId'],
        'X-Exam-Id': exam_id,
        'X-Candidate-Id': t['candidateId'],
    })
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            data = json.loads(resp.read().decode('utf-8'))
            uploaded.append({'clientId': t['clientId'], 'score': int(data.get('finalScore', 0))})
    except urllib.error.HTTPError as e:
        errors.append({'clientId': t['clientId'], 'error': '%d: %s' % (e.code, e.read().decode('utf-8', 'ignore'))})
    except Exception as e:
        errors.append({'clientId': t['clientId'], 'error': str(e)})
    finally:
        try:
            os.remove(db_path)
        except OSError:
            pass

try:
    os.rmdir(work_dir)
except OSError:
    pass

print(json.dumps({'uploaded': len(uploaded), 'scores': uploaded, 'errors': errors}))
'@
    [System.IO.File]::WriteAllText($pyScriptPath, $pySource, (New-Object System.Text.UTF8Encoding($false)))
    $specPath = Join-Path $work 'submit_spec.json'
    $spec = @{
        examId = $examId
        totalScore = $paper.totalScore
        workDir = $work
        questions = $allQuestionsSpec
        tasks = @($submitTasks | ForEach-Object { @{ clientId = $_.clientId; candidateId = $_.candidateId; classId = $_.classId; name = $_.name; studentId = $_.studentId } })
    } | ConvertTo-Json -Depth 30
    [System.IO.File]::WriteAllText($specPath, $spec, (New-Object System.Text.UTF8Encoding($false)))

    $pyStdout = @(& $PythonExe $pyScriptPath $specPath)
    if ($LASTEXITCODE -ne 0 -or $pyStdout.Count -eq 0) { throw ('模拟交卷脚本执行失败：' + ($pyStdout | Out-String)) }
    $uploadResult = ($pyStdout[-1].ToString() | ConvertFrom-Json)

    $scoreMap = @{}
    foreach ($s in $uploadResult.scores) { $scoreMap[$s.clientId] = [int]$s.score }
    foreach ($t in $submitTasks) {
        if ($scoreMap.ContainsKey($t.clientId)) {
            $t.item.submitted = $true
            foreach ($key in $sectionTotals.Keys) {
                $t.item.progress[$key] = @{ answered = [int]$sectionTotals[$key]; total = [int]$sectionTotals[$key] }
            }
        } else {
            Write-Warning "考生 $($t.classId)/$($t.name) 答卷上传未成功，保持未提交状态。"
        }
    }
    if ($uploadResult.errors.Count -gt 0) {
        Write-Warning ("有 {0} 份模拟答卷上传失败，首个错误：{1}" -f $uploadResult.errors.Count, $uploadResult.errors[0].error)
    }

    $submittedPerClass = @{}
    foreach ($cid in $classes) {
        $submittedPerClass[$cid] = @($loggedIn | Where-Object { $_.student.classId -eq $cid -and $_.submitted }).Count
    }

    $clientProc = Start-TestApp $ClientExe (Join-Path $work 'client-appdata')
    $clientInnerPid = $clientProc.Id

    $sw = [Diagnostics.Stopwatch]::StartNew()
    $prefilled = $false
    while ($sw.Elapsed.TotalSeconds -lt 45 -and -not $prefilled) {
        $clientRoot = Get-WindowRootByPid $clientInnerPid
        if (-not $clientRoot) { Start-Sleep -Milliseconds 300; continue }
        $ok = (Set-EditById $clientRoot 'class-id' $manualStudent.classId) -and
              (Set-EditById $clientRoot 'student-name' $manualStudent.name) -and
              (Set-EditById $clientRoot 'student-id' $manualStudent.studentId)
        if ($ok) {
            Start-Sleep -Milliseconds 600
            $btn = Find-ByAutomationId $clientRoot 'login-button'
            if ($btn -and $btn.Current.IsEnabled) { $prefilled = $true }
        }
        if (-not $prefilled) { Start-Sleep -Milliseconds 400 }
    }

    Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class Win32Focus { [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd); }' -ErrorAction SilentlyContinue
    $cgp = Get-Process -Id $clientInnerPid -ErrorAction SilentlyContinue
    if ($cgp -and $cgp.MainWindowHandle -ne [IntPtr]::Zero) {
        [Win32Focus]::SetForegroundWindow($cgp.MainWindowHandle) | Out-Null
    }

    Write-Host ''
    Write-Host '================ 测试环境已就绪 ================' -ForegroundColor Green
    Write-Host ("模拟考试人数：{0} 人（{1} 人已模拟登录在线 + 1 人已在客户端预填）" -f $studentCount, $loggedIn.Count)
    $classSummary = ($classes | ForEach-Object { $cid = $_; $cnt = @($students | Where-Object { $_.classId -eq $cid }).Count; "$cid ($cnt 人)" }) -join '、'
    Write-Host ("班级数量：{0} 个 -> {1}" -f $classCount, $classSummary)
    $submitSummary = ($classes | ForEach-Object { $cid = $_; $sNum = if ($submittedPerClass.ContainsKey($cid)) { $submittedPerClass[$cid] } else { 0 }; $tNum = @($students | Where-Object { $_.classId -eq $cid }).Count; "$cid 提交 $sNum/$tNum 人" }) -join '、'
    Write-Host ("各班模拟已提交：{0}" -f $submitSummary)
    $scoreValues = @($loggedIn | Where-Object { $_.submitted } | ForEach-Object { $scoreMap[$_.clientId] } | Sort-Object)
    if ($scoreValues.Count -gt 0) {
        $avgScore = [Math]::Round((($scoreValues | Measure-Object -Average).Average), 1)
        Write-Host ("真实评分结果：已上传评分 {0} 人，最低 {1} 分，最高 {2} 分，平均 {3} 分" -f $scoreValues.Count, $scoreValues[0], $scoreValues[-1], $avgScore)
    }
    $nameLenStats = (2, 3, 4 | ForEach-Object { $len = $_; $cnt = @($students | Where-Object { $_.name.Length -eq $len }).Count; "$len 字 $cnt 人" }) -join '、'
    Write-Host ("姓名字数分布：{0}" -f $nameLenStats)
    $statusText = if ($prefilled) { '已校验可登录' } else { '已填入输入框（未在超时内检测到登录按钮可用，请手动检查网络连接）' }
    Write-Host ("客户端已预填：班级 {0}，姓名 {1}，学号 {2} [{3}]" -f $manualStudent.classId, $manualStudent.name, $manualStudent.studentId, $statusText)
    Write-Host ("前端实时加载地址：http://127.0.0.1:{0}（修改 ui/ 下 CSS/HTML/JS 保存后会自动刷新窗口生效，无需重新编译）" -f $FrontendPort)
    Write-Host '未自动点击登录，可直接在客户端窗口点击“登录”验证；按 Ctrl+C 结束测试并清理环境。' -ForegroundColor Yellow
    Write-Host '==============================================='

    $httpClient = New-Object System.Net.Http.HttpClient
    $httpClient.Timeout = [TimeSpan]::FromSeconds(3)
    $heartbeatUrl = 'http://127.0.0.1:41731/api/heartbeat'
    $cancelHandler = [ConsoleCancelEventHandler]{ param($sender, $e) $script:stopRequested = $true; $e.Cancel = $true }
    [Console]::add_CancelKeyPress($cancelHandler)

    $startTime = Get-Date
    while (-not $script:stopRequested) {
        if ($DurationSec -gt 0 -and ((Get-Date) - $startTime).TotalSeconds -ge $DurationSec) { break }
        if ($serverProc.HasExited) { Write-Warning '服务端进程已退出，停止心跳循环。'; break }
        $tasks = New-Object System.Collections.ArrayList
        $contents = New-Object System.Collections.ArrayList
        foreach ($item in $loggedIn) {
            $json = (@{
                clientId = $item.clientId
                student = $item.student
                examId = $examId
                progress = $item.progress
                submitted = $item.submitted
                lanIp = '127.0.0.1'
            } | ConvertTo-Json -Depth 20 -Compress)
            $content = New-Object System.Net.Http.StringContent($json, [Text.Encoding]::UTF8, 'application/json')
            [void]$contents.Add($content)
            [void]$tasks.Add($httpClient.PostAsync($heartbeatUrl, $content))
        }
        if ($tasks.Count -gt 0) {
            try { [System.Threading.Tasks.Task]::WhenAll([System.Threading.Tasks.Task[]]$tasks.ToArray()).GetAwaiter().GetResult() | Out-Null } catch {}
        }
        foreach ($c in $contents) { $c.Dispose() }
        for ($i = 0; $i -lt 10 -and -not $script:stopRequested; $i++) { Start-Sleep -Milliseconds 100 }
    }
} finally {
    if ($cancelHandler) { [Console]::remove_CancelKeyPress($cancelHandler) }
    if ($httpClient) { $httpClient.Dispose() }
    $env:PATH = $originalPathEnv
    if ($null -ne $originalTauriConfig) { $env:TAURI_CONFIG = $originalTauriConfig } else { Remove-Item Env:TAURI_CONFIG -ErrorAction SilentlyContinue }
    if ($clientProc) { Stop-ProcessTreeByRootId $clientProc.Id }
    if ($serverProc) { Stop-ProcessTreeByRootId $serverProc.Id }
    if ($devServerProc) { Stop-ProcessTreeByRootId $devServerProc.Id }
    Start-Sleep -Milliseconds 500
    if ($serverResultsDir -and (Test-Path $serverResultsDir)) {
        if (-not $resultsRootExisted) {
            Remove-Item -Recurse -Force $serverResultsDir -ErrorAction SilentlyContinue
        } elseif ($preExistingResultFiles) {
            Get-ChildItem -Path $serverResultsDir -File -Recurse -Force -ErrorAction SilentlyContinue | Where-Object { -not $preExistingResultFiles.Contains($_.FullName) } | Remove-Item -Force -ErrorAction SilentlyContinue
            Get-ChildItem -Path $serverResultsDir -Directory -Recurse -Force -ErrorAction SilentlyContinue | Sort-Object { $_.FullName.Length } -Descending | Where-Object { -not (Get-ChildItem -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue) } | Remove-Item -Force -ErrorAction SilentlyContinue
        }
        if ($resultsRootExisted -and -not (Get-ChildItem -LiteralPath $serverResultsDir -Force -ErrorAction SilentlyContinue)) {
            Remove-Item -LiteralPath $serverResultsDir -Force -ErrorAction SilentlyContinue
        }
    }
    if ($hadGlobalState) {
        if (Test-Path $stateBackup) { Copy-Item $stateBackup $globalStateFile -Force -ErrorAction SilentlyContinue }
    } else {
        Remove-Item $globalStateFile -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
    Write-Host '测试环境已清理。'
}
