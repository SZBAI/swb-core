# swb-core

《影之诗：超凡世界》（Shadowverse: Worlds Beyond）的 Rust 对局引擎，带 Python 绑定和批量自博弈环境，用于强化学习训练和搜索。

> [!WARNING]
> **活跃开发提示**：本项目处于持续高频迭代阶段，引擎接口、规则包结构（`bundle.json`）、观察格式、动作编码及单卡规则实现随时可能发生**破坏性变更（Breaking Changes）**，且部分卡效仍在逐卡对照核验中。不保证向后兼容，生产或正式赛事场景请慎重使用并自行锁定 commit / 规则包哈希。

> [!IMPORTANT]
> **非官方与版权声明**：本项目为独立社区开源研究项目，与 **Cygames, Inc.** 及《影之诗：超凡世界》（Shadowverse: Worlds Beyond）官方组织、开发或运营团队**无任何关联、合作或背书关系**。《影之诗：超凡世界》的游戏规则、卡牌名称、卡牌数值与文本等相关知识产权及版权均归 **Cygames, Inc.** 所有。

## 来源

本项目基于 [SWB-RL](https://github.com/jacklee12312/SWB-RL)（作者 jacklee12312，MIT License）改进和优化而来。最初的版本从 SWB-RL 的 Python 引擎逐位移植，RNG 调用顺序、状态指纹和 112 维动作掩码都和上游一致，并用逐步差分做过验收。之后经历了第 9、10 弹扩展、按客户端行为修正规则、新增观察格式、批量环境和搜索模块等改动，现在和上游的代码差异已经很大。

许可证沿用上游的 MIT，见 [LICENSE](LICENSE)。

## 性能

测试机器为 AMD Ryzen 7 7800X3D（8 核 16 线程），Windows 11。两边使用相同的 7 副 QR 牌组，每步从合法动作中随机选一个，不含网络推理。swb-core 走训练路径 `BatchEnv.step_rl_into`（obs_v3 + oracle + 防循环掩码），2048 局并行，跑 1000 步；SWB-RL 用 1 或 16 个独立进程，每个跑 30 秒。所有配置在同一时段交错测三轮，取中位数：

| 版本 | 1 线程 步/秒 | 16 线程 步/秒 | 16 线程 局/秒 |
| --- | --- | --- | --- |
| SWB-RL，obs v1 | 1,352 | 11,382 | 126 |
| SWB-RL，obs v4.1 | 381 | 3,341 | 37 |
| swb-core 上一版（`2f8c47b`） | 64,850 | 458,699 | 5,120 |
| swb-core 当前 | 105,178 | 834,472 | 9,315 |
| swb-core 当前，PGO 构建 | 124,286 | 908,130 | 10,137 |

- 当前版本比上一版快约 60%（同一轮内两两对比的中位数：1 线程 1.62 倍，16 线程 1.64 倍），16 线程约为 SWB-RL v4.1 的 250 倍。对局结果和上一版逐字节一致。
- 提速来自四处：事件只分发给监听该事件的卡；死亡结算只复制将要离场的实体；线程缓存分配器 `src/talloc.rs`；观察哈希整段跳过全零字。
- PGO 构建再快约 10–20%：上表测得 +18%（1 线程）和 +9%（16 线程），另做的 13 对交错配对测得 +16% 和 +21%。对局结果与普通构建一致。构建方法见下文。
- 单核只算合法掩码、不编码观察时约 19 万步/秒（上一版约 10 万）；复制一个对局状态约 1 µs。
- 16 线程的单轮波动最大约 20%。两边的观察格式不同，规则版本也不完全相同，所以只能看作量级对比。这些数字也不代表训练闭环的吞吐。

## 数据

| 文件 | 内容 |
| --- | --- |
| `data/bundle.json` | 982 张卡的定义和结构化规则树（`swb-core-bundle/1`）。修改规则时直接编辑这个文件，`tests/bundle.rs` 负责校验。 |
| `data/catalog.json` | 可收集卡（887 张）、训练排除名单及其规则、可训练卡（886 张）。 |
| `data/decks/fixtures.json` | 7 副国际服 QR 固定牌组。 |

卡牌名称和游戏内容的相关权利归原权利人所有。

## 构成

| 模块 | 内容 |
| --- | --- |
| `src/mt.rs` | 和 CPython 3.12 `random.Random` 逐位一致的 MT19937。 |
| `src/bundle.rs` | 加载 `data/bundle.json`，直接解释其中的规则树。 |
| `src/state.rs`、`src/val.rs` | 扁平状态。 |
| `src/engine/` | 规则执行：命令分发、出牌、效果解释器、事件队列、触发与纹章、死亡结算、回合流程。 |
| `src/fingerprint.rs` | 确定性状态指纹。 |
| `src/env.rs` | 动作编码、合法掩码、墓地翻页和截断。 |
| `src/obs.rs` | `uint8` 观察：obs_v2（896 B）、obs_v3（1024 B）和 oracle 观察（256 B）。 |
| `src/batch.rs` | 常驻线程池批量环境，结果直接写入调用方的缓冲区。 |
| `src/talloc.rs` | 线程缓存分配器：小块内存按尺寸分级，在线程本地缓存复用。 |
| `src/search/` | 确定化、回合规划、PIMC 教师、跨对局 GPU 批量叶子评估、数据生成。 |
| `src/py.rs` | pyo3 接口：单局 `Game` 和批量 `BatchEnv`。 |

## 构建

需要 stable Rust（开发时使用 1.97）和 Python 3.12。

```powershell
cargo build --release --features python
Copy-Item target\release\swb_core.dll python\swb_core.pyd
```

Linux 上复制的是 `target/release/libswb_core.so` 到 `python/swb_core.so`。也可以用 `maturin build --release`。

不带 `python` feature 的构建会覆盖同名的动态库，所以复制要紧跟在 Python 构建之后。

默认 feature `talloc` 会把 `src/talloc.rs` 装成全局分配器。在自己的 Rust 程序里依赖本 crate 并使用别的 `#[global_allocator]` 时，关掉默认 feature。

### PGO 构建（可选）

```powershell
rustup component add llvm-tools-preview
python -B tools\pgo_build.py
```

脚本先做插桩构建，跑一遍 RL、自对弈和教师搜索负载（`tools/pgo_workload.py`），再用采集到的 profile 重新编译，结果写到 `python\swb_core.pyd`（Linux 上是 `python/swb_core.so`），在上面的测试机上约 3–4 分钟。改动引擎代码后要重新跑：旧 profile 只会让速度变慢，不影响结果。

## 测试与基准

```powershell
cargo test --release                     # bundle 与卡目录一致；2000 局随机构筑能跑完且可复现；MT19937 与 CPython 一致；分配器压力测试
python -B tools\selftest.py              # pyo3 接口和 clone 独立性
cargo run --release --example bench -- data\bundle.json data\decks\fixtures.json 3000
python -B tools\batch_bench.py --envs 2048 --threads 16
python -B tools\rl_bench.py --envs 2048 --threads 16 --steps 1000  # README 性能表口径
```

## Python 用法

```python
import swb_core
swb_core.load_bundle("data/bundle.json")
g = swb_core.Game(deck_a_ids, class_a, deck_b_ids, class_b, seed)
g.reset(seed)
mask = g.mask()          # bytes[112]
g.step(action)           # (reward, terminated, truncated)
h = g.clone_game()       # memcpy 级复制

env = swb_core.BatchEnv(pairs, seeds, threads=16)
obs, mask = env.reset()  # uint8，扁平 [N*OBS_SIZE] / [N*112]
obs, mask, rew, done, dp = env.step(actions_int64)
# 零分配：预先分配 numpy 缓冲区，原地写入
env.step_into(actions_int64, obs, mask, rew_f32, done_u8, dp_u8)
# 训练路径：obs_v3 + oracle + 防循环掩码
env.step_rl_into(actions, obs_v3, oracle, mask, reward, done, decision_player)
```

## 许可证

MIT，见 [LICENSE](LICENSE)。
