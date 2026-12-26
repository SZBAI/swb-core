# 🩸 swb-core (`blood` 分支)

![swb-core blood 分支，相对 Rust 版的速度倍率](assets/banner.svg)

`swb-core` 的独立 Blood 语言实现（Linux 与 Windows x86-64），编译为不依赖 Rust 运行时的原生动态库（`libswb.so` / `swb.dll`）与 C 头文件 `swb.h`。差分验证与规则表生成可选配合并列目录的 Rust `main` 分支（`../swb-core`）。

## 🩸 能力概览

- **完整卡池与规则**：支持 `v2.2.0` 规则包全部 1,064 张卡牌（其中 965 张可收集，含第 11 弹星光冰雪节）与完整对局流程——起手换牌、额外 PP、出牌、进化与超进化、战斗结算、护符、融合、信仰、奥义、徽记、持续效果、嵌套选择、变身、离场替代与胜负判定。规则在构建期编译为常量表，运行时无需 Python 解释。
- **Python 兼容接口**：
  - `python/swb_native.py`：提供与 Rust 版对齐的 `Game`、`BatchEnv`、`new_game`、`describe_action`、`scenario`、`live_position`、`live_view`，支持 V2 / V3 / V4 观察、V4 未知字段与批量防循环，可直接用于批量自博弈训练与评测。
  - `python/swb_search.py`：提供搜索教师 `Teacher`（`act`、`analyze`，可接价值与策略网络）、自对弈 `play_match` 与 `generate`，以及基于公开信息的 M1 搜索（`m1_search_game`、`m1_search_batch`）。
  - 单文件扩展 `swb_core.pyd` / `swb_core.so`：内含规则、数据与上述接口，可直接 `import swb_core`，供按该文件名加载引擎的程序使用。
  - `python/swb_blood.py`：提供轻量套牌校验（`Catalog`）、单局重放（`replay`）与批量快速模拟（`battles`）。
- **原生多世界与斩杀搜索**：基于当前行动方公开可见信息进行多世界采样、有限步推演与公开斩杀搜索（深度上限 32，默认最多展开 512 节点），不读取未公开手牌或牌库顺序。
- **套牌校验与构筑编辑**：支持职业、可收集性、同名最多 3 张与 40 张长度校验，以及显式卡池下的增删改与候选枚举。

## 💉 快速开始

### 环境要求

- Linux x86-64（含 WSL2）：Blood 0.0.23、Clang 18+、Python 3.10+
- Windows x86-64：PowerShell 7、Blood 0.0.23、官方 LLVM（`winget install LLVM.LLVM`）、Python 3.12
- 可选：并列检出的 `../swb-core` 与 Rust 工具链（仅用于重新生成规则表或双引擎差分验证）

Blood 0.0.23 将编译缓存移至工作区之外；如设置 `BLOOD_CACHE_DIR`，请使用检出目录之外的路径。现有基准记录保留各自实测的编译器版本。

### 构建与验证

```bash
bash build.sh          # 编译 out/libswb.so、out/libswb_fast.so、单文件扩展 out/swb_core.so、C 头文件 out/swb.h 与 CLI out/swb-decks
bash test_native.sh    # 运行全部原生单元测试（833 项）
bash verify.sh         # 可选：与 ../swb-core 运行双引擎差分与基准对照
```

构建产物默认输出至 `out/`。如需指定自定义工具链目录，可设置环境变量 `SWB_TOOLCHAIN`。

Windows 使用对应的 PowerShell 脚本，产物为 `out/swb.dll`、`out/swb_fast.dll`、`out/swb_core.pyd`、`out/swb.h` 与 `out/swb-decks.exe`：

```powershell
pwsh -File build.ps1
pwsh -File test_native.ps1
```

双引擎差分需要让 `PYTHONPATH` 同时包含 `python`、`tools` 和 Rust 扩展 `swb_core` 所在目录：

```bash
python3 python/test_divergence.py                                       # 曾出现分歧的对局与局面
python3 python/compare_live.py 1000000 20000 --mode legal --workers 4   # 新种子整局对照，另有 custom、live 与 resume
python3 python/compare_teacher.py 0 100000 --seconds 60 --mode net      # 教师逐决策对照，另有 plain
python3 python/compare_match.py --seconds 60                            # play_match 与 generate
```

### 单文件扩展

将 `out` 中的 `swb_core.pyd`（或 `swb_core.so`）放入 `PYTHONPATH` 即可，依赖 NumPy（在 Python 3.12 上测试）。规则数据已内嵌，`load_bundle` 会拒绝内容不同的规则包：

```bash
PYTHONPATH=out python3 -c "import swb_core; print(swb_core.version(), swb_core.load_bundle('../swb-core/data/bundle.json'))"
```

`version()` 返回 `2.2.0+blood`。Linux 版在加载时通过 `/proc/self/fd` 打开内嵌的规则库，需要可用的 `/proc`。

### Python 使用示例

批量环境（需先加载规则包，接口与 Rust 版 `swb_core` 一致）：

```bash
PYTHONPATH=python python3 - <<'PY'
import json
from pathlib import Path
import swb_native as swb

swb.load_bundle("../swb-core/data/bundle.json")
cards = json.loads(Path("supported.json").read_text())
deck = lambda c: ([x["id"] for x in cards if x["collectible"] and x["class_id"] in (0, c)] * 3)[:40]
env = swb.BatchEnv([(deck(1), 1, deck(2), 2)], [42], threads=1)
obs, mask = env.reset()
print(obs.shape, mask.shape, int(mask.sum()))
PY
```

轻量套牌校验与对局模拟：

```bash
PYTHONPATH=python python3 - <<'PY'
import json
from pathlib import Path
from swb_blood import Catalog, replay, battles

cards = json.loads(Path("supported.json").read_text())
decks = []
for leader in (1, 2):
    pool = [c["id"] for c in cards if c["collectible"] and c["class_id"] in (0, leader)]
    decks.append((leader, (pool * 3)[:40]))
assert all(Catalog().validate(decks))
ids = decks[0][1] + decks[1][1]
decision = replay(ids, seed=42, picks=(0, 0))
print(decision.seat, decision.hand, decision.legal, decision.lethal())
print(battles(ids, range(3)))
PY
```

C 接口定义见构建生成的 `out/swb.h`。

## 🫀 性能与验证

在 Ryzen 7 7800X3D（Blood `--opt 3 --lto full` vs Rust release，`v2.2.0` 1,064 卡规则包）上，与 Rust 版输出逐字节一致：

- 单线程批量环境（256 路 × 160 步，SHA-256 一致）：Linux V3 **445.5k 步/秒（2.19×）**、V4 **416.2k 步/秒（2.23×）**，Windows V3 **492.4k 步/秒（2.12×）**、V4 **452.5k 步/秒（2.24×）**。
- 原生对战与推演：固定世界推演 **2.71×**，关键词对战 **2.94×**，完整构筑对战 **2.39×**，混合牌组对战 **2.49×**，套牌校验 **2.43×**。
- 搜索教师逐决策对照：无网络约 **1.9×**，接网络约 **1.15×**。
- 详细基准数据见 [RESULTS.md](RESULTS.md)，完整校验记录见 [CHECKED.md](CHECKED.md)，攻击结算核查见 [COMBAT.md](COMBAT.md)。

## 🩹 已知缺口

- 教师搜索合并重复局面的口径与 Rust 不同：Blood 会多合并一些等价局面，因此搜索计数不同，约 0.2%–0.3% 的决策在分数或线路上有差别，约 0.03% 选择了不同动作。两边都关闭合并后，结果与计数完全一致。
- M1 搜索不支持换牌阶段，会抛出 `ValueError`。Rust 版可以搜索。换牌请使用 `Teacher.act` 或固定规则。
- `fingerprint()` 与 Rust 版不通用，一个引擎保存的对局不能用另一个引擎的指纹校验。
- `live_view` 导出的 JSON 与 Rust 版可以互相读取，重建后的合法动作与双版本观察一致，但部分字段的写法不同（例如来源名称、修正的拆分方式），不能直接比较文本。
