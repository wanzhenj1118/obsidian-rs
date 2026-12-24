use std::path::Path;

use crate::macros::DEFAULT_MACROS_TEX;

pub fn ensure_demo_vault(vault_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(vault_dir)?;
    let meta_dir = vault_dir.join(".obsidian-rs");
    std::fs::create_dir_all(&meta_dir)?;

    let macros_path = meta_dir.join("macros.tex");
    if !macros_path.exists() {
        std::fs::write(&macros_path, DEFAULT_MACROS_TEX)?;
    }

    let welcome = vault_dir.join("欢迎使用 Obsidian-RS.md");
    if !welcome.exists() {
        std::fs::write(
            &welcome,
            r#"# 欢迎使用 Obsidian-RS

纯 Rust 原生打造的轻量级 Markdown + LaTeX **Live Preview** 编辑器——**无 Electron、无 WebView**。

> 光标移入任意公式会自动展开为 LaTeX 源码，离开后自动渲染。支持中文输入法（拼音 / 双拼 / 五笔）与深色模式。

## 行内公式 `$...$`

在正文中自然混排公式，例如欧拉公式 $e^{i\pi} + 1 = 0$，范数不等式 $\norm{x + y} \le \norm{x} + \norm{y}$，以及内积 $\inner{u}{v} = u^\top v$。

试着用鼠标点击上面的公式，或者用方向键移进去修改它。

## 多行对齐 `aligned`

$$
\begin{aligned}
\nabla \cdot \mathbf{E} &= \frac{\rho}{\eps_0} \\
\nabla \cdot \mathbf{B} &= 0 \\
\nabla \times \mathbf{E} &= -\pd{\mathbf{B}}{t} \\
\nabla \times \mathbf{B} &= \mu_0 \mathbf{J} + \mu_0 \eps_0 \pd{\mathbf{E}}{t}
\end{aligned}
$$

## 分段函数 `cases`

$$
f(x) = \begin{cases}
\frac{\sin x}{x}, & x \neq 0 \\
1, & x = 0
\end{cases}
$$

## 矩阵环境

$$
A = \begin{pmatrix}
\lambda_1 & 1 & 0 \\
0 & \lambda_1 & 1 \\
0 & 0 & \lambda_2
\end{pmatrix}, \qquad
\det\begin{bmatrix}
a & b \\
c & d
\end{bmatrix} = ad - bc
$$

## 自定义宏

点击左下角的 **∑ 自定义宏** 按钮即可编辑 `.obsidian-rs/macros.tex`，保存后所有公式自动刷新。

$$
\hat{\theta} = \argmax_{\theta \in \R^d} \E_{x \sim p}\left[ \log q_\theta(x) \right] - \lambda \norm{\theta}_2^2
$$

也可以直接在当前文档里定义局部宏：

$$
\newcommand{\KL}[2]{D_{\mathrm{KL}}\!\left(#1 \,\|\, #2\right)}
\KL{P}{Q} = \sum_{x \in \mathcal{X}} P(x) \log \frac{P(x)}{Q(x)}
$$

---

## 快捷键

- `Cmd + S`：保存当前文件
- `Cmd + N`：新建笔记
- `Cmd + W`：关闭标签页
- `Cmd + O`：打开本地仓库文件夹
- `Cmd + \`：展开 / 折叠文件树
- `Cmd + E`：切换 Live Preview / 源码模式
- `Cmd + Shift + L`：切换深色 / 浅色模式
- `Cmd + = / -`：缩放字号
"#,
        )?;
    }

    let linear_algebra = vault_dir.join("线性代数笔记.md");
    if !linear_algebra.exists() {
        std::fs::write(
            &linear_algebra,
            r#"# 线性代数：奇异值分解 (SVD)

任意矩阵 $A \in \R^{m \times n}$ 都可以分解为：

$$
A = U \Sigma V^\top, \qquad
\Sigma = \begin{bmatrix}
\sigma_1 & & 0 \\
 & \ddots & \\
0 & & \sigma_r
\end{bmatrix}
$$

其中 $\sigma_1 \ge \sigma_2 \ge \dots \ge \sigma_r > 0$ 为奇异值，满足 $\rank(A) = r$。

## 性质

- 迹与 Frobenius 范数：$\norm{A}_F^2 = \Tr(A^\top A) = \sum_{i=1}^r \sigma_i^2$
- 谱范数：$\norm{A}_2 = \sigma_1$
- 伪逆矩阵：$A^+ = V \Sigma^+ U^\top$

关联笔记：[[欢迎使用 Obsidian-RS]]
"#,
        )?;
    }

    let sub_dir = vault_dir.join("专题");
    std::fs::create_dir_all(&sub_dir)?;
    let prob = sub_dir.join("概率论速记.md");
    if !prob.exists() {
        std::fs::write(
            &prob,
            r#"# 概率论速记

## 高斯分布

$$
p(x \mid \mu, \Sigma) = \frac{1}{(2\pi)^{d/2} \abs{\Sigma}^{1/2}} \exp\left( -\frac{1}{2} (x - \mu)^\top \Sigma^{-1} (x - \mu) \right)
$$

## 贝叶斯定理

$$
\Prob(H \mid D) = \frac{\Prob(D \mid H) \Prob(H)}{\Prob(D)}
$$
"#,
        )?;
    }

    Ok(())
}
