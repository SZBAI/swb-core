# swb-core 2.2.0

《影之诗：超凡世界》（Shadowverse: Worlds Beyond）的非官方 Rust 对局引擎。可以用两副固定套牌和一个种子复现一局，在某次选择处分出多条路线，也可以通过 Python 和 NumPy 批量运行对局。

**从 0.1.0 升级时请先读[迁移指南](docs/compatibility.md)。** Rust 接口和 Cargo 功能开关有破坏性变更。Python 仍然导入 `swb_core`，动作空间仍是 112 维。旧版 V3 观察末尾的 40 个保留字节现在承载公开信息，复用模型前请核对解码器。

[`blood` 分支](https://github.com/SZBAI/swb-core/tree/blood)是同一套规则的 Blood 语言实现，单线程批量对局约为本版的 2.2 倍。

## 从 2.1 升级

- **第 11 弹星光冰雪节**。规则包增至 1,064 张卡，新增卡牌见[测试](tests/winterfest.rs)。原有 982 张卡的索引不变，新卡接在其后。按卡牌数量建立词表的模型须重新导出词表。旧规则包保存在 [data/archive](data/archive)。
- **结算顺序**。同时离场的谢幕曲先排队，再处理由此触发的反应。合并土之印不会让等待中的谢幕曲提前结算。被吸收的土之印计为消失，会触发对应效果。
- **手牌身份**。手牌变身后视为新的对象，不再响应变身前已发生的事件。
- **公开信息**。搜索在选择中途重新抽样对手手牌时，待处理的反应改由抽样出的手牌决定，不再沿用真实暗牌。
- **搜索**。状态键的算法已更换，不要与旧版保存的键比较。束搜索减少了局面复制，[等价性说明](docs/proofs/beam/README.md)列出了论证与边界。

以上结算改动通过了回归测试，尚未逐项用客户端回放核对。

## 从 2.0 升级

Rust 调用方需要重新编译，重置、枚举合法动作和编码观察等操作现在会返回错误。可参考[独立宿主示例](examples/checked_host.rs)和[迁移清单](docs/compatibility.md)。

- 修正「伽罗塔德 对 泽特」（10954120）的回合结束减费。进入回合结束结算时已在手中的牌按当时的生命值判断，随后回血不会取消符合条件的减费。结算中抽到的牌使用当前生命值。
- 使用 112 维动作接口时，每方最多有 9 张手牌和 5 个场位。超限局面会返回错误。需要自定义容量时使用 Rust 的 `Engine` 命令接口。
- V4 根据当前历史记录统计双方的公开事件。手动编辑场景后请调用 `env.invalidate_decision()`。
- Python 批处理遇到故障行时，请先读取 `errors()`、保存输入，再重置该行。读取已隔离的行会抛出 `RuntimeError`。

## 从 0.1.0 升级

- **规则结算**。命令经过合法性检查后进入结算。中途需要玩家选择时，引擎保存尚未完成的动作和事件，选择完成后从暂停处继续。用[维护指南](docs/architecture.md)追踪第一处分歧。
- **构筑和分支**。可以按赛制和职业建立卡池，逐张检查候选牌。搜索可从同一个决策点分别尝试多个动作，核对各分支的后继状态。
- **观察和搜索**。批处理支持 Compact、V3 和 V4。公开策略只读当前玩家可见的信息与合法掩码。隐藏信息采样、公开局面还原和策略回调的约束见[搜索与策略](docs/compatibility.md#搜索与策略)。
- **按需编译**。只做规则校验时可以单独编译内核。批处理、搜索和 Python 扩展逐层开启。

随附的[规则包](data/bundle.json)包含 1,064 张卡和 1,382 条规则。[卡目录](data/catalog.json)列出 965 张可收集牌，[示例牌组](data/decks/fixtures.json)提供 7 副固定输入。实际回放仍有动作和结算差异，详见[验证范围与已知差异](docs/verification.md#验证范围与已知差异)。

卡目录的 `trainable` 列表包含 964 张牌。初始牌组采样暂不纳入「帕梅拉的舞蹈」（10233310），因为回合结束时重设数值与较早的临时加成到期如何交互仍待核实。引擎保留该牌的实现，详见[卡目录中的排除记录](data/catalog.json)。

## 快速开始

用 [rustup](https://rustup.rs) 安装 Rust，在仓库根目录执行命令时会自动使用 [rust-toolchain.toml](rust-toolchain.toml) 固定的 1.97.1。Windows 上的 Rust 1.101.0 无法编译 Python 扩展。首次构建需要取得 Cargo.lock 锁定的依赖。依赖已缓存时可以加 `--offline`。只验证规则包无需 Python。

```sh
cargo run --locked --no-default-features --example check_bundle -- data/bundle.json
cargo test --locked
```

### 从 Python 执行第一步

使用 Python 3.12 和 NumPy。在虚拟环境中运行以下命令，然后从仓库根目录执行示例。示例直接读取仓库内的规则包和牌组。

```sh
python -m pip install .
python -B tools/selftest.py
```

```python
import json
from pathlib import Path
import swb_core as sc

print(sc.version(), sc.action_size())
cards, rules, digest = sc.load_bundle(str(Path("data/bundle.json").resolve()))
a, b = json.loads(Path("data/decks/fixtures.json").read_text(encoding="utf8"))[:2]
g = sc.Game(a["card_ids"], a["class_id"], b["card_ids"], b["class_id"], 7)
g.reset(7)
reward, terminated, truncated = g.step(g.legal_actions()[0])
print(cards, rules, digest, reward, terminated, truncated)
```

示例执行第一步。继续对局时，每一步都重新读取合法动作，遇到 `terminated` 或 `truncated` 就停止。切换规则包请启动新进程。批处理示例见 [rl_bench.py](tools/rl_bench.py)。

## Rust 功能开关

| Cargo 选项 | 可用功能 |
| --- | --- |
| `--no-default-features` | 规则包、状态、结算、指纹、卡池与构筑，无需 Rayon 或 Python |
| `--no-default-features --features environment` | 上述功能及动作编码、观察、批处理和 Rayon |
| `--no-default-features --features search` | 再加入搜索、还原、推演和公开信息采样 |
| 默认 | `search` 与 `thread-cache`，后者设置进程全局分配器 |
| `--features python` | 默认功能和 PyO3 扩展，Python 3.12 ABI |

宿主使用自有分配器时关闭默认功能，显式选择 `search` 或 `python`。只运行内核测试时要选择相应测试目标，完整集成测试依赖环境和搜索层。

## 一局从哪里开始

1. 调用 [load_bundle](src/bundle/load.rs) 安装一次规则。增量构筑用 [DeckPool](src/deck/pool.rs) 和 [DeckDraft](src/deck.rs) 筛选候选，完整牌组用 `validate_constructed_deck` 或带卡池的 `pool.validate`。
2. 用 [Engine::new](src/engine/mod.rs) 创建引擎，用 `reset(Some(seed))?` 开局。通过 `legal_commands()?` 读取合法命令并调用 `try_apply(&command)?`，或用 [Env](src/env.rs) 处理 `action-112-v2` 的掩码和动作。
3. 暂停时只向 `decision_player()` 请求选择。回合归属看 `current_player()`。二者可不同。终局后由调用者重开，批处理按其接口约定自动重开。
4. 调试时在动作边界调用 `validate_boundary()`，用 [check_matches](examples/check_matches.rs) 批量复查。同一个局面需要多个后继时可用 `Env::fork_step`。

可运行示例见 [命令校验](tests/checked_commands.rs)、[分支核对](examples/check_matches.rs)、[公开搜索](tests/rollout_policy.rs) 和 [构筑](tests/deck_pool.rs)。

## 报告规则问题

先用[最小复现步骤](docs/architecture.md#做一个最小复现)找到第一处分歧。请附上引擎版本、规则包摘要、可公开的起始局面或合成牌组与种子、动作序列、预期结果和实际结果。涉及随机效果时，请标明哪些信息未知。请勿提交账号标识或含个人信息的原始日志。

## 本地开发

以下 PowerShell 命令适用于已有依赖缓存的 Windows 开发环境。手动构建的扩展与其他构建共享 DLL 文件名，构建完成后立即复制。运行测试前核对 `swb_core.__file__`，尤其是同时装有其他版本时。

```powershell
cargo build --offline --locked --release --features python --lib
if ($LASTEXITCODE -ne 0) { throw "build failed" }
New-Item -ItemType Directory -Force python | Out-Null
Copy-Item -LiteralPath target/release/swb_core.dll -Destination python/swb_core.pyd
$env:PYTHONPATH = (Resolve-Path python).Path
python -B tools/selftest.py --module-dir python
```

## 可复现测量

[验收步骤](docs/verification.md)包括独立构建、公开场面还原、逐步差分和配对比较。

```powershell
cargo run --offline --locked --release --example bench -- data/bundle.json data/decks/fixtures.json 5000
cargo run --offline --locked --release --example workloads -- data/bundle.json 4
python -B tools/rl_bench.py --envs 2048 --threads 1 --steps 1000
python -B tools/rl_bench.py --envs 2048 --threads 16 --steps 1000
```

[compare](examples/compare.rs) 交错启动两个版本，保留预热、每轮结果和中位数。两边需要相同的规则包、编译参数、线程数、种子和工作量。先对照结果，再读吞吐。训练环境计时包含观察、掩码与重开，不包含网络训练。批处理基准从合法动作中随机选择，采用 V3 观察、oracle 输出和防循环掩码。搜索示例使用启发式估值，不衡量模型胜率。

## 来源与许可

项目源自 jacklee12312 的 [SWB-RL](https://github.com/jacklee12312/SWB-RL)。早期版本从 Python 移植到 Rust，后续独立演进。代码沿用 [MIT 许可证](LICENSE)，保留上游及贡献者署名。

本项目与 Cygames, Inc. 及游戏运营团队无关联，未经官方背书。游戏名称、卡牌名称、文本等游戏内容的相关权利归各自权利人所有。代码许可证不授予第三方内容的使用权。
