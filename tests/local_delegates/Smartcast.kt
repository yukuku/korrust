import delegates.library.*
fun invalid(): Int { val text: String? by NullableCell(); if (text != null) return text.length; return 0 }
