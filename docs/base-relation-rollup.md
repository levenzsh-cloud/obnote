# .base Relation + Rollup

设计借鉴 quiet-md（MIT）的 lookup/rollup 字段模型，自研实现；
数据不引入第二真相：relation 就存在笔记 Properties 的链接列表里，
行即笔记、文件即真相不变。

## Relation

笔记 frontmatter：

```yaml
任务: ["[[任务/编辑器三模式验收]]", "[[任务/图谱与 Canvas 打磨]]"]
```

单链接 `owner: "[[某人]]"` 同样可作 relation。目标解析顺序：
精确路径 > 路径+.md > 路径后缀 > 标题；同级多候选按路径字典序，
保证确定性。未解析目标在表格里灰显计数，不报错。

`.base` 里声明候选集（编辑器搜索选笔记的范围）：

```yaml
properties:
  任务:
    displayName: 任务
    relation: 任务            # 简写：目标文件夹
  # 或：
  # relation:
  #   folder: 任务
  #   filter: 'done == false'
```

表格 relation 列显示 chip（点击跳转，Cmd/Ctrl 点击新 Tab），
点单元格空白打开编辑器：搜索、多选 toggle 即写回、清空、完成；
键盘 ↑↓/Enter/Esc。写回用路径形式 `[[任务/xxx]]` 避免重名歧义，
清空写 `[]`。看板卡片同样显示 chip。

反向关系派生计算、不写文件：`incoming("任务")` 列出「哪些笔记的
任务 relation 指向我」，双向一致由构造保证。

## Rollup / Lookup

公式里经 relation 聚合目标笔记属性：

```yaml
formulas:
  任务数: rollup("任务", "done", "count")
  完成率: rollup("任务", "done", "checked")
  总工时: rollup("任务", "hours", "sum")
  最近截止: rollup("任务", "due", "earliest")
  任务清单: lookup("任务", "file.name")
  被引用数: rollupIncoming("任务", "file.name", "count")
```

聚合：`count`（目标个数，含属性缺失）/ `sum` / `avg` / `min` /
`max` / `earliest` / `latest` / `checked`（布尔完成率 %）/
`list`（原样）/ `unique`（去重保序）/ `join`（合并文本，
第四参数分隔符）。目标列可为属性、`formula.<名>`、`file.*`、`tags`。

语义：属性缺失/Null 跳过（count 除外）；sum/avg 只算可转数字的值、
类型混杂跳过；空集 count=0、list=[]、其余 Null（不把「没数据」
误读为 0）；min/max 全日期按日期、全数字按数字、否则按文本；
checked 无布尔值时 Null。循环 relation（甲→乙→甲 互相 rollup）
有深度防护，返回 Null 不死循环。

`related("任务")` 返回目标标题列表。rollup 公式列可排序、筛选、
分组，与普通公式列一致。

## 列页脚统计 summaries

```yaml
views:
  - type: table
    summaries:        # ObNote 扩展字段
      formula.总工时: sum
      formula.完成率: avg
```

基于当前筛选行集聚合，表格底部一行显示。

## 公式函数库（本刀扩充）

字符串：`lower/upper/trim/contains/startsWith/endsWith/replace/
concat/coalesce/split`；列表：`join/first/last/unique/contains`；
日期：`year/month/day/weekday`（1=周一）、`dateAdd(d, n, "day|week|
month|year")`（月末钳制）、`dateDiff(a, b)`；数学：`sqrt/pow`
（原有 `round/abs/floor/ceil/min/max/if/isEmpty/length/number/
string/date/today/now` 不变）。

## 插件 API

`data.query` 新增 `computed: {"完成率": "rollup(\"任务\",\"done\",\"checked\")"}`，
结果逐行放进 `computed` 字段；filter 里也可直接用 rollup。

## 性能

rollup 公式列走单元格缓存（`base::CellCache`）：索引变化清空，
`invalidate` 按反向关系只失效受影响行（变更笔记 + 引用它/被它
引用的笔记）。bench `base_rollup_2000`：2000 笔记全表计算 +
单任务增量失效，实测 debug 29ms，预算 debug 80ms / release 40ms。
