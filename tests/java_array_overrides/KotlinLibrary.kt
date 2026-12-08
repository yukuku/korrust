package arraycontracts
interface Projected { fun read(values: Array<out String>?): Array<out String>? }
interface NullableRoot { fun read(values: Array<String>?): Array<String>? }
interface NonnullComponents { fun read(values: Array<String>): Array<String> }
