---
title: Markdown Test
tags:
  - test
  - render
status: draft
rating: 4
---

# Heading 1

## Heading 2

### Heading 3

#### Heading 4

##### Heading 5

###### Heading 6

Plain paragraph with **bold**, *italic*, ***bold italic***, ~~strikethrough~~, ==highlight==, and `inline code`.
A soft line break follows this line
and continues here. Escaped \*asterisks\* and a #tag plus #nested/tag.

---

## Lists

- Bullet one
- Bullet two
  - Nested bullet
    - Deeper bullet
- Bullet three

1. First
2. Second
   1. Nested ordered
   2. Another
3. Third

- [ ] Open task
- [x] Done task
- [-] Cancelled task (custom status)

## Links

Wikilink: [[Linked Note]], alias: [[Linked Note|custom alias]], heading: [[Linked Note#Section A]].
Missing note: [[Does Not Exist]].
Markdown link: [Example](https://example.com) and autolink <https://obsidian.md>.

## Quote and callouts

> A plain blockquote
> spanning two lines.
>> Nested quote.

> [!note] Note callout
> Body of the note callout with **bold**.

> [!warning]- Folded warning
> Hidden until expanded.

> [!tip]+ Open tip
> Visible by default.

## Code

```js
function greet(name) {
  return `Hello, ${name}!`; // comment
}
```

```python
def add(a, b):
    return a + b
```

## Table

| Left | Center | Right |
|:-----|:------:|------:|
| a    | b      | c     |
| **bold** | `code` | [[Linked Note]] |

## Math

Inline math $E = mc^2$ and a block:

$$
\int_0^1 x^2\,dx = \frac{1}{3}
$$

## Footnotes

Here is a footnote reference[^1] and another[^note].

[^1]: The first footnote.
[^note]: A named footnote.

## Embeds

![[sample.png]]

![[sample.png|120]]

![[Linked Note#Section A]]

## Mermaid

```mermaid
graph LR
  A[Start] --> B{Choice}
  B -->|yes| C[Done]
  B -->|no| A
```

## HTML and comments

<details><summary>HTML details</summary>Inside details.</details>

Visible text %%hidden comment%% more visible text.

Line with <kbd>Ctrl</kbd> + <kbd>C</kbd>.
